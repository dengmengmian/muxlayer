import { useEffect, useMemo, useState } from "react";
import {
  RotateCcw,
  ShieldAlert,
  Trash2,
  RefreshCw,
  CheckCircle2,
  Clock,
  FolderOpen,
} from "lucide-react";
import { Button, Notice, Tag } from "@/components/ui";
import { Checkbox } from "@/components/cleanup/Bits";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import {
  formatBytes,
  formatIso,
  localizeBackendText,
} from "@/lib/cleanupFormat";
import { quarantineStateKey, riskTone, sourceKey } from "@/lib/cleanupR3Format";
import { useI18n } from "@/lib/i18n";
import { useCleanupR3 } from "@/store/cleanupR3";
import type { QuarantineEntryView } from "@/types/cleanupR3";
import type { Tone } from "@/components/ui";

function qStateTone(state: string): Tone {
  switch (state) {
    case "quarantined":
      return "warn";
    case "purging":
      return "bad";
    case "moving":
      return "wait";
    case "restored":
      return "live";
    case "purged":
      return "neutral";
    case "failed":
    case "recovery_required":
      return "bad";
    default:
      return "neutral";
  }
}

type Filter = "all" | "active" | "restored" | "purged" | "attention";

function matchFilter(entry: QuarantineEntryView, filter: Filter): boolean {
  if (filter === "active")
    return entry.state === "quarantined" || entry.state === "moving";
  if (filter === "restored") return entry.state === "restored";
  if (filter === "purged") return entry.state === "purged";
  if (filter === "attention")
    return (
      entry.state === "recovery_required" ||
      entry.state === "failed" ||
      entry.state === "purging"
    );
  return true;
}

export function QuarantinePage() {
  const { t, locale } = useI18n();
  const view = useCleanupR3((s) => s.quarantine);
  const loading = useCleanupR3((s) => s.quarantineLoading);
  const error = useCleanupR3((s) => s.quarantineError);
  const selected = useCleanupR3((s) => s.quarantineSelected);
  const restoringId = useCleanupR3((s) => s.restoringId);
  const load = useCleanupR3((s) => s.loadQuarantine);
  const loadMore = useCleanupR3((s) => s.loadMoreQuarantine);
  const toggle = useCleanupR3((s) => s.toggleQuarantine);
  const clearSel = useCleanupR3((s) => s.clearQuarantineSelection);
  const restore = useCleanupR3((s) => s.restoreQuarantine);
  const createPurgePlan = useCleanupR3((s) => s.createPurgePlan);
  const planBusy = useCleanupR3((s) => s.filePlanBusy);
  const planError = useCleanupR3((s) => s.filePlanError);
  const clearPlanError = useCleanupR3((s) => s.clearFilePlanError);
  const [filter, setFilter] = useState<Filter>("all");

  useEffect(() => {
    clearPlanError();
    void load();
  }, [load, clearPlanError]);

  const entries = useMemo(() => view?.entries ?? [], [view]);
  const filtered = useMemo(
    () => entries.filter((e) => matchFilter(e, filter)),
    [entries, filter]
  );
  const selectable = entries.filter((e) => e.state === "quarantined");
  const allSelected =
    selectable.length > 0 && selectable.every((e) => selected.has(e.entryId));
  const selectedEntries = entries.filter((e) => selected.has(e.entryId));
  const selectedBytes = selectedEntries.reduce((s, e) => s + e.bytes, 0);

  const handleRestore = async (entry: QuarantineEntryView) => {
    const ok = await restore(entry.entryId);
    if (ok) {
      toast(
        "success",
        t("cleanup.quarantine.restoredToast", { title: entry.title })
      );
    } else {
      toast(
        "error",
        localizeBackendText(
          useCleanupR3.getState().quarantineError ??
            t("cleanup.quarantine.restoreFailed"),
          locale
        )
      );
    }
  };

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-5">
      <div className="mx-auto max-w-[1320px] pb-8 pt-4">
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div>
            <h2 className="text-[17px] font-semibold">
              {t("cleanup.quarantine.title")}
            </h2>
            <p className="mt-0.5 text-xs text-text-secondary">
              {t("cleanup.quarantine.subtitle")}
            </p>
          </div>
          <Button kind="default" busy={loading} onClick={() => void load()}>
            <RefreshCw className="size-3.5" />
            {t("cleanup.refresh")}
          </Button>
        </div>

        <div className="mt-3">
          <Notice tone="warn">{t("cleanup.quarantine.notFreedNotice")}</Notice>
        </div>
        {error && (
          <div className="mt-3">
            <Notice tone="bad">{localizeBackendText(error, locale)}</Notice>
          </div>
        )}
        {planError && (
          <div className="mt-3">
            <Notice tone="bad">
              {t(`cleanup.error.${planError.code}`, "") ||
                localizeBackendText(planError.message, locale)}
              {t(`cleanup.error.${planError.code}`, "") && planError.message ? (
                <div className="text-[11px] opacity-80">
                  {localizeBackendText(planError.message, locale)}
                </div>
              ) : null}
            </Notice>
          </div>
        )}

        {view && (
          <div className="mt-3 grid grid-cols-2 gap-2 sm:grid-cols-4">
            <div className="rounded-lg border border-border bg-card px-3 py-2">
              <div className="text-xs text-text-secondary">
                {t("cleanup.quarantine.occupied")}
              </div>
              <div className="text-lg font-semibold tabular-nums">
                {formatBytes(view.activeBytes)}
              </div>
              <div className="text-[11px] text-text-muted">
                {t("cleanup.quarantine.countHint", { n: view.activeCount })}
              </div>
            </div>
            <div className="rounded-lg border border-border bg-card px-3 py-2">
              <div className="text-xs text-text-secondary">
                {t("cleanup.quarantine.allEntries")}
              </div>
              <div className="text-lg font-semibold tabular-nums">
                {view.count}
              </div>
              <div className="text-[11px] text-text-muted">
                {t("cleanup.quarantine.allEntriesHint")}
              </div>
            </div>
            <div className="rounded-lg border border-border bg-card px-3 py-2 sm:col-span-2">
              <div className="text-xs text-text-secondary">
                {t("cleanup.quarantine.policy")}
              </div>
              <div className="text-[13px] font-medium">
                {view.autoPurgeDays === 0
                  ? t("cleanup.quarantine.policyNever")
                  : t("cleanup.quarantine.policyDays", {
                      n: view.autoPurgeDays,
                    })}
              </div>
              <div className="text-[11px] text-text-muted">
                {t("cleanup.quarantine.policyHint")}
              </div>
            </div>
          </div>
        )}

        {loading && !view && (
          <div className="mt-6 flex items-center gap-2 rounded-lg border border-border bg-card px-4 py-6 text-sm text-text-secondary">
            <span className="spinner" aria-hidden="true" />
            {t("cleanup.quarantine.loading")}
          </div>
        )}

        {view && !loading && (
          <>
            <div className="mt-3 flex flex-wrap items-center gap-2">
              <select
                aria-label={t("cleanup.quarantine.filterLabel")}
                value={filter}
                onChange={(e) => setFilter(e.target.value as Filter)}
                className="h-8 rounded-md border border-border bg-card px-2 text-[13px]"
              >
                <option value="all">
                  {t("cleanup.quarantine.filter.all")}
                </option>
                <option value="active">
                  {t("cleanup.quarantine.filter.active")}
                </option>
                <option value="restored">
                  {t("cleanup.quarantine.filter.restored")}
                </option>
                <option value="purged">
                  {t("cleanup.quarantine.filter.purged")}
                </option>
                <option value="attention">
                  {t("cleanup.quarantine.filter.attention")}
                </option>
              </select>
              <Button
                kind="ghost"
                disabled={selectable.length === 0}
                onClick={() =>
                  allSelected
                    ? clearSel()
                    : selectable.forEach((e) => toggle(e.entryId, true))
                }
              >
                {allSelected
                  ? t("cleanup.quarantine.clearSelect")
                  : t("cleanup.quarantine.selectAll")}
              </Button>
              <span className="text-[11px] text-text-muted">
                {t("cleanup.quarantine.recoveryHint")}
              </span>
            </div>

            {filtered.length === 0 ? (
              <div className="mt-4 flex flex-col items-center gap-1.5 rounded-lg border border-border bg-card px-6 py-10 text-center">
                <ShieldAlert
                  className="size-5 text-text-muted"
                  aria-hidden="true"
                />
                <h3 className="text-sm font-semibold">
                  {entries.length === 0
                    ? t("cleanup.quarantine.emptyTitle")
                    : t("cleanup.quarantine.noMatch")}
                </h3>
                <p className="text-xs text-text-secondary">
                  {entries.length === 0
                    ? t("cleanup.quarantine.emptyDesc")
                    : t("cleanup.quarantine.noMatchDesc")}
                </p>
              </div>
            ) : (
              <ul className="mt-3 divide-y divide-border overflow-hidden rounded-lg border border-border bg-card">
                {filtered.map((entry) => {
                  const canRestore =
                    entry.state === "quarantined" && entry.recoverable;
                  return (
                    <li
                      key={entry.entryId}
                      className="flex items-start gap-2 px-3 py-2.5"
                    >
                      <div className="mt-0.5">
                        <Checkbox
                          checked={
                            selected.has(entry.entryId) &&
                            entry.state === "quarantined"
                          }
                          disabled={entry.state !== "quarantined"}
                          label={entry.title}
                          onChange={(c) => toggle(entry.entryId, c)}
                        />
                      </div>
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span
                            className="truncate text-[13px] font-semibold"
                            title={entry.title}
                          >
                            {entry.title}
                          </span>
                          <Tag tone={qStateTone(entry.state)}>
                            {t(quarantineStateKey(entry.state), entry.state)}
                          </Tag>
                          <Tag tone="neutral">
                            {t(sourceKey(entry.source), entry.source)}
                          </Tag>
                          <Tag tone={riskTone(entry.risk)}>
                            {t(`cleanup.r3.risk.${entry.risk}`, entry.risk)}
                          </Tag>
                          {entry.kind === "dir" && (
                            <Tag tone="neutral">
                              {t("cleanup.quarantine.dirTag")}
                            </Tag>
                          )}
                          {entry.state === "quarantined" && !entry.present && (
                            <Tag tone="bad">
                              {t("cleanup.quarantine.missing")}
                            </Tag>
                          )}
                        </div>
                        <div
                          className="truncate font-mono text-[11px] text-text-muted"
                          title={entry.originalPath}
                        >
                          {t("cleanup.quarantine.originalPath", {
                            path: entry.originalPath,
                          })}
                        </div>
                        <div className="mt-0.5 flex flex-wrap items-center gap-x-2 text-[11px] text-text-secondary">
                          <span className="flex items-center gap-1">
                            <Clock className="size-3" aria-hidden="true" />
                            {formatIso(entry.createdAt, locale)}
                          </span>
                          <span>
                            {t("cleanup.quarantine.files", { n: entry.files })}
                          </span>
                          {entry.restoredAt && (
                            <span>
                              {t("cleanup.quarantine.restoredAt", {
                                time: formatIso(entry.restoredAt, locale),
                              })}
                            </span>
                          )}
                          {entry.purgedAt && (
                            <span>
                              {t("cleanup.quarantine.purgedAt", {
                                time: formatIso(entry.purgedAt, locale),
                              })}
                            </span>
                          )}
                        </div>
                        {entry.error && (
                          <div className="mt-0.5 text-[11px] text-warning">
                            {localizeBackendText(entry.error, locale)}
                          </div>
                        )}
                        {entry.state === "quarantined" && entry.present && (
                          <div className="mt-0.5 text-[11px] text-text-muted">
                            {t("cleanup.quarantine.restoreHint")}
                          </div>
                        )}
                        {entry.state === "recovery_required" && (
                          <>
                            <div className="mt-0.5 text-[11px] text-warning">
                              {t("cleanup.quarantine.recoveryHintRow")}
                            </div>
                            <div
                              className="mt-0.5 truncate font-mono text-[11px] text-text-muted"
                              title={entry.quarantinePath}
                            >
                              {t("cleanup.quarantine.quarantinePath", {
                                path: entry.quarantinePath,
                              })}
                            </div>
                          </>
                        )}
                      </div>
                      <div className="flex flex-none flex-col items-end gap-1">
                        <span className="text-xs font-semibold tabular-nums">
                          {formatBytes(entry.bytes)}
                        </span>
                        {entry.state === "recovery_required" && (
                          <Button
                            kind="ghost"
                            className="h-6 px-1.5"
                            title={t("cleanup.quarantine.revealQuarantine")}
                            aria-label={t(
                              "cleanup.quarantine.revealQuarantine"
                            )}
                            onClick={() => {
                              void cleanupApi
                                .revealInFinder(entry.quarantinePath)
                                .catch(() =>
                                  toast(
                                    "error",
                                    t("cleanup.smart.revealFailed")
                                  )
                                );
                            }}
                          >
                            <FolderOpen className="size-3" />
                          </Button>
                        )}
                        <span className="text-[10px] text-text-muted">
                          {entry.state === "quarantined"
                            ? t("cleanup.quarantine.occupiedShort")
                            : entry.state === "purged"
                              ? t("cleanup.quarantine.freedShort")
                              : ""}
                        </span>
                        {canRestore ? (
                          <Button
                            kind="default"
                            className="h-6 px-2 text-[11px]"
                            busy={restoringId === entry.entryId}
                            disabled={restoringId !== null}
                            onClick={() => void handleRestore(entry)}
                          >
                            <RotateCcw className="size-3" />
                            {t("cleanup.quarantine.restore")}
                          </Button>
                        ) : entry.state === "restored" ? (
                          <span className="flex items-center gap-1 text-[11px] text-success">
                            <CheckCircle2
                              className="size-3"
                              aria-hidden="true"
                            />
                            {t("cleanup.quarantine.restoredTag")}
                          </span>
                        ) : entry.state === "purged" ? (
                          <span className="text-[11px] text-text-muted">
                            {t("cleanup.quarantine.purgedTag")}
                          </span>
                        ) : null}
                      </div>
                    </li>
                  );
                })}
              </ul>
            )}
            {view && (view.totalCount ?? entries.length) > entries.length && (
              <div className="mt-3 flex justify-center">
                <Button
                  kind="default"
                  busy={loading}
                  disabled={loading}
                  onClick={() => void loadMore()}
                >
                  {t("cleanup.quarantine.loadMore", {
                    n: (view.totalCount ?? entries.length) - entries.length,
                  })}
                </Button>
              </div>
            )}

            <div className="mt-4 flex flex-wrap items-center gap-2 border-t border-border pt-3">
              <div className="text-xs text-text-secondary">
                {t("cleanup.quarantine.selectionSummary", {
                  n: selectedEntries.length,
                  size: formatBytes(selectedBytes),
                })}
              </div>
              <div className="ml-auto flex items-center gap-2">
                <Button
                  kind="danger"
                  busy={planBusy}
                  disabled={selectedEntries.length === 0}
                  onClick={() => void createPurgePlan()}
                >
                  <Trash2 className="size-3.5" />
                  {t("cleanup.quarantine.purgeButton", {
                    n: selectedEntries.length,
                  })}
                </Button>
              </div>
            </div>
          </>
        )}
      </div>
    </div>
  );
}

export default QuarantinePage;
