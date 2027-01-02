import { useCallback, useEffect, useMemo, useState } from "react";
import { Layers } from "lucide-react";
import { Button } from "@/components/ui";
import { Checkbox } from "@/components/cleanup/Bits";
import {
  CleanupPageShell,
  EmptyState,
  PageHeader,
  SummaryBar,
  Toolbar,
} from "@/components/cleanup/r8";
import { toast } from "@/components/common/Toast";
import { formatBytes } from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import {
  globalCandidatesView,
  globalPlanCreate,
  globalSelectionSet,
  type GlobalCandidateView,
  type GlobalCandidatesView,
} from "@/lib/cleanupUnifiedApi";
import { useCleanupR3 } from "@/store/cleanupR3";

const MODULE_LABEL: Record<string, string> = {
  smart: "Smart",
  large: "Large",
  dupes: "Dupes",
  dev: "Dev",
  apps: "Apps",
};

function selectableCandidate(c: GlobalCandidateView): boolean {
  if (!c.eligible || c.protection !== "allowed") return false;
  if (c.keepPath && c.keepPath === c.path) return false;
  return true;
}

export function GlobalCandidatesPage() {
  const { t } = useI18n();
  const setFilePlan = useCleanupR3((s) => s.setFilePlan);
  const [view, setView] = useState<GlobalCandidatesView | null>(null);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const refresh = useCallback(async (ids?: string[]) => {
    setLoading(true);
    setError(null);
    try {
      const next = ids
        ? await globalSelectionSet(ids)
        : await globalCandidatesView();
      setView(next);
      if (ids) setSelected(new Set(next.selectedIds));
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const candidates = useMemo(
    () =>
      [...(view?.candidates ?? [])].sort((a, b) => {
        if (a.eligible !== b.eligible) return a.eligible ? -1 : 1;
        return b.accounting.allocatedBytes - a.accounting.allocatedBytes;
      }),
    [view]
  );
  const selectableIds = useMemo(
    () => candidates.filter(selectableCandidate).map((c) => c.candidateId),
    [candidates]
  );

  const applySelection = async (next: Set<string>) => {
    setSelected(next);
    setBusy(true);
    setError(null);
    try {
      const updated = await globalSelectionSet([...next]);
      setView(updated);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  const toggle = (id: string, checked: boolean) => {
    const next = new Set(selected);
    if (checked) next.add(id);
    else next.delete(id);
    void applySelection(next);
  };

  const createPlan = async () => {
    if (selected.size === 0) return;
    setBusy(true);
    setError(null);
    try {
      const plan = await globalPlanCreate([...selected]);
      setFilePlan(plan);
      void refresh();
    } catch (e) {
      const message = e instanceof Error ? e.message : String(e);
      setError(message);
      toast("error", message);
    } finally {
      setBusy(false);
    }
  };

  const accounting = view?.accounting;

  return (
    <CleanupPageShell>
      <PageHeader
        title={t("cleanup.tab.global")}
        subtitle={t("cleanup.global.subtitle")}
        actions={
          <>
            <Button kind="default" busy={loading} onClick={() => void refresh()}>
              {t("cleanup.refresh")}
            </Button>
            <Button
              kind="primary"
              busy={busy}
              disabled={selected.size === 0}
              onClick={() => void createPlan()}
            >
              {t("cleanup.global.createPlan")} ({selected.size})
            </Button>
          </>
        }
      />
      {error && <div className="cleanup-error">{error}</div>}
      {accounting && (
        <SummaryBar
          main={formatBytes(accounting.selectedBytes)}
          label={t("cleanup.global.selected")}
          parts={[
            {
              value: formatBytes(accounting.eligibleBytes),
              label: t("cleanup.global.eligible"),
            },
            {
              value: formatBytes(accounting.recommendedBytes),
              label: t("cleanup.global.recommended"),
            },
            {
              value: formatBytes(accounting.estimatedReclaimableBytes),
              label: t("cleanup.global.estimatedReclaimable"),
            },
          ]}
        />
      )}
      <Toolbar>
        {view && (
          <span className="text-xs text-text-secondary">
            {Object.entries(view.sourceCounts)
              .map(([k, n]) => `${MODULE_LABEL[k] ?? k} ${n}`)
              .join(" · ")}
          </span>
        )}
        <Button
          kind="default"
          disabled={busy || selectableIds.length === 0}
          onClick={() => void applySelection(new Set(selectableIds))}
        >
          {t("cleanup.rust.select_all")}
        </Button>
        <Button
          kind="default"
          disabled={busy || selected.size === 0}
          onClick={() => void applySelection(new Set())}
        >
          {t("cleanup.rust.clear_selection")}
        </Button>
      </Toolbar>
      {candidates.length === 0 ? (
        <EmptyState
          icon={Layers}
          title={t("cleanup.global.emptyTitle")}
          description={t("cleanup.global.emptyDesc")}
        />
      ) : (
        <div className="cleanup-list">
          {candidates.map((c) => {
            const enabled = selectableCandidate(c);
            const checked = selected.has(c.candidateId);
            return (
              <div
                key={c.candidateId}
                className="flex items-start gap-3 rounded-lg border border-border bg-card px-3.5 py-2.5"
                data-disabled={!enabled}
              >
                <Checkbox
                  checked={checked}
                  disabled={!enabled || busy}
                  label={c.path}
                  onChange={(v) => toggle(c.candidateId, v)}
                />
                <div className="min-w-0 flex-1">
                  <div className="truncate text-sm font-medium" title={c.path}>
                    {c.path}
                  </div>
                  <div className="mt-0.5 text-xs text-text-secondary">
                    {c.sourceModules
                      .map((m) => MODULE_LABEL[m] ?? m)
                      .join(" + ")}
                    {" · "}
                    {c.kind === "dir"
                      ? t("cleanup.global.dir")
                      : t("cleanup.global.file")}
                    {" · "}
                    {formatBytes(c.accounting.allocatedBytes)}
                    {!c.eligible && ` · ${t("cleanup.global.notSelectable")}`}
                    {c.protection === "protected" &&
                      ` · ${t("cleanup.global.protected")}`}
                    {c.keepPath === c.path &&
                      ` · ${t("cleanup.global.keepCopy")}`}
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      )}
    </CleanupPageShell>
  );
}

export default GlobalCandidatesPage;
