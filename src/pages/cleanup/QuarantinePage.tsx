import { useEffect, useMemo, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  RotateCcw,
  ShieldAlert,
  Trash2,
} from "lucide-react";
import { Button, Notice } from "@/components/ui";
import {
  CleanupPageShell,
  EmptyState,
  IconBadge,
  PageHeader,
  SelectionBar,
} from "@/components/cleanup/r8";
import { Checkbox } from "@/components/cleanup/Bits";
import { toast } from "@/components/common/Toast";
import {
  formatBytes,
  formatIso,
  localizeBackendText,
} from "@/lib/cleanupFormat";
import { quarantineStateKey, sourceKey } from "@/lib/cleanupR3Format";
import { useI18n } from "@/lib/i18n";
import { useCleanupR3 } from "@/store/cleanupR3";
import type { QuarantineEntryView } from "@/types/cleanupR3";
import { cn } from "@/lib/utils";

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
  const [expanded, setExpanded] = useState<string | null>(null);
  const [showHistory, setShowHistory] = useState(false);

  useEffect(() => {
    clearPlanError();
    void load();
  }, [load, clearPlanError]);

  const entries = useMemo(() => view?.entries ?? [], [view]);
  const active = useMemo(
    () => entries.filter((e) => e.state === "quarantined"),
    [entries]
  );
  const others = useMemo(
    () => entries.filter((e) => e.state !== "quarantined"),
    [entries]
  );
  const selectedEntries = active.filter((e) => selected.has(e.entryId));
  const selectedBytes = selectedEntries.reduce((sum, e) => sum + e.bytes, 0);

  const handleRestore = async (entry: QuarantineEntryView) => {
    const ok = await restore(entry.entryId);
    if (ok) {
      toast("success", t("cleanup.r8.quarantine.restored"));
    } else {
      const raw =
        useCleanupR3.getState().quarantineError ??
        t("cleanup.quarantine.restoreFailed");
      const localized = localizeBackendText(raw, locale);
      const conflict =
        /conflict|already exists|存在/i.test(localized) ||
        /EXISTS|CONFLICT/i.test(raw);
      toast(
        "error",
        conflict ? t("cleanup.r8.quarantine.restoreConflict") : localized
      );
    }
  };

  const renderRow = (entry: QuarantineEntryView, isActive: boolean) => {
    const open = expanded === entry.entryId;
    const checked = selected.has(entry.entryId);
    return (
      <li key={entry.entryId}>
        <div
          className={cn(
            "flex items-center gap-3 border-b border-border px-4 py-3 last:border-b-0 hover:bg-hover",
            checked && "bg-selected/50"
          )}
        >
          {isActive ? (
            <Checkbox
              checked={checked}
              label={entry.title}
              onChange={(c) => toggle(entry.entryId, c)}
            />
          ) : (
            <span className="w-[15px]" />
          )}
          <IconBadge icon={ShieldAlert} tone={isActive ? "amber" : "neutral"} />
          <button
            type="button"
            className="min-w-0 flex-1 text-left"
            onClick={() => setExpanded(open ? null : entry.entryId)}
          >
            <span className="block truncate text-[13px] font-semibold">
              {entry.title}
            </span>
            <span className="mt-0.5 block truncate text-[11px] text-text-secondary">
              {t(sourceKey(entry.source), entry.source)} ·{" "}
              {formatIso(entry.createdAt, locale)}
              {!isActive
                ? ` · ${t(quarantineStateKey(entry.state), entry.state)}`
                : ""}
            </span>
          </button>
          <span className="cleanup-num w-[82px] text-[13px] font-semibold">
            {formatBytes(entry.bytes)}
          </span>
          <div className="flex flex-none items-center gap-1">
            {isActive ? (
              <>
                <Button
                  kind="default"
                  className="!h-7 !px-2.5 !text-[11px]"
                  busy={restoringId === entry.entryId}
                  onClick={() => void handleRestore(entry)}
                >
                  <RotateCcw className="size-3" aria-hidden />
                  {t("cleanup.r8.restore")}
                </Button>
                <Button
                  kind="ghost"
                  className="!h-7 !px-2 !text-[11px]"
                  aria-label={t("cleanup.r8.purge")}
                  title={t("cleanup.r8.purge")}
                  onClick={() => void createPurgePlan([entry.entryId])}
                >
                  <Trash2 className="size-3.5 text-error" aria-hidden />
                </Button>
              </>
            ) : null}
            <button
              type="button"
              className="rounded-md p-1 text-text-muted hover:bg-hover hover:text-text-primary"
              aria-label={t("cleanup.r8.details")}
              onClick={() => setExpanded(open ? null : entry.entryId)}
            >
              {open ? (
                <ChevronDown className="size-4" />
              ) : (
                <ChevronRight className="size-4" />
              )}
            </button>
          </div>
        </div>
        {open ? (
          <div className="border-b border-border bg-card-secondary px-4 py-2.5 text-[11px] text-text-secondary">
            <div className="break-all font-mono text-text-muted">
              {entry.originalPath}
            </div>
            <div className="mt-1 flex flex-wrap gap-x-3 gap-y-1">
              <span>{t(sourceKey(entry.source), entry.source)}</span>
              {entry.reason ? (
                <span>
                  {t(entry.reason, localizeBackendText(entry.reason, locale))}
                </span>
              ) : null}
              {entry.files > 0 ? (
                <span>{t("cleanup.r8.itemCount", { n: entry.files })}</span>
              ) : null}
              {entry.risk ? (
                <span>{t(`cleanup.r3.risk.${entry.risk}`, entry.risk)}</span>
              ) : null}
            </div>
            {entry.error ? (
              <div className="mt-1 text-warning">
                {localizeBackendText(entry.error, locale)}
              </div>
            ) : null}
          </div>
        ) : null}
      </li>
    );
  };

  const activeBytes = view?.activeBytes ?? 0;
  const activeCount = view?.activeCount ?? active.length;

  return (
    <CleanupPageShell
      footer={
        active.length > 0 && selectedEntries.length > 0 ? (
          <SelectionBar
            selectedText={t("cleanup.r8.selected", {
              n: selectedEntries.length,
              size: formatBytes(selectedBytes),
            })}
            hint={t("cleanup.r8.quarantine.selectHint")}
            onClear={clearSel}
            clearLabel={t("cleanup.r8.clearSelection")}
            actionLabel={t("cleanup.r8.purge")}
            onAction={() => void createPurgePlan()}
            busy={planBusy}
            danger
          />
        ) : undefined
      }
    >
      <PageHeader
        title={t("cleanup.r8.quarantine.title")}
        subtitle={
          activeCount > 0
            ? t("cleanup.r8.quarantine.summary", {
                n: activeCount,
                size: formatBytes(activeBytes),
              })
            : undefined
        }
        actions={
          active.length > 0 ? (
            <Button
              kind="danger"
              busy={planBusy}
              onClick={() => void createPurgePlan(active.map((e) => e.entryId))}
            >
              <Trash2 className="size-3.5" aria-hidden />
              {t("cleanup.r8.quarantine.emptyAll")}
            </Button>
          ) : undefined
        }
      />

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

      {loading && !view ? (
        <div className="cleanup-panel flex items-center gap-2 px-4 py-10 text-sm text-text-secondary">
          <span className="spinner" aria-hidden />
          {t("cleanup.scanning")}
        </div>
      ) : null}

      {view ? (
        <>
          {active.length > 0 ? (
            <>
              <div className="mb-3 flex flex-wrap items-center gap-2 text-xs text-text-secondary">
                <Notice tone="neutral">
                  {t("cleanup.r8.quarantine.notFreed")}
                </Notice>
              </div>
              <ul className="cleanup-panel">
                {active.map((entry) => renderRow(entry, true))}
              </ul>
              {view.count > entries.length ? (
                <div className="mt-3 text-center">
                  <Button
                    kind="default"
                    busy={loading}
                    onClick={() => void loadMore()}
                  >
                    {t("cleanup.disk.loadMore")}
                  </Button>
                </div>
              ) : null}
            </>
          ) : (
            <EmptyState
              icon={ShieldAlert}
              title={t("cleanup.r8.quarantine.emptyTitle")}
              description={t("cleanup.r8.quarantine.emptyDesc")}
            />
          )}

          {others.length > 0 ? (
            <div className="mt-5">
              <button
                type="button"
                className="mb-2 flex items-center gap-1.5 text-xs font-medium text-text-secondary hover:text-text-primary"
                onClick={() => setShowHistory((v) => !v)}
              >
                {showHistory ? (
                  <ChevronDown className="size-3.5" aria-hidden />
                ) : (
                  <ChevronRight className="size-3.5" aria-hidden />
                )}
                {t("cleanup.r8.ov.recent")} ({others.length})
              </button>
              {showHistory ? (
                <ul className="cleanup-panel">
                  {others.map((entry) => renderRow(entry, false))}
                </ul>
              ) : null}
            </div>
          ) : null}
        </>
      ) : null}
    </CleanupPageShell>
  );
}

export default QuarantinePage;
