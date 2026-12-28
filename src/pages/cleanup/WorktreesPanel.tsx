import { useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import {
  ChevronDown,
  ChevronRight,
  FolderOpen,
  RefreshCw,
  Search,
  Shield,
} from "lucide-react";
import {
  Button,
  Inspector,
  InspectorSection,
  Notice,
  Tag,
} from "@/components/ui";
import { cleanupApi, cleanupErrorText } from "@/lib/cleanupApi";
import { formatBytes, localizeBackendText } from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import { useCleanup } from "@/store/cleanup";
import { cn } from "@/lib/utils";
import {
  candidateIdsForProject,
  cleanableRows,
  findProjectById,
  type WorktreeInfo,
} from "@/types/cleanup";
import { Checkbox, integrationTone } from "@/components/cleanup/Bits";

function worktreeRemovalBlocker(
  w: WorktreeInfo,
  t: (key: string, vars?: Record<string, string | number>) => string
): string | null {
  if (w.prunable) return t("cleanup.wt.block.prunable");
  if (w.isMain) return t("cleanup.wt.block.main");
  if (w.locked) return t("cleanup.wt.block.locked");
  if (w.detached || !w.branch || !w.branchFull)
    return t("cleanup.wt.block.detached");
  if (w.outsideRoots) return t("cleanup.wt.block.outside");
  if (!w.accessible) return t("cleanup.wt.block.inaccessible");
  if (w.gitStatusUnknown) return t("cleanup.wt.block.git_unknown");
  if (w.building) return t("cleanup.wt.block.building");
  if (w.activeState === "active") return t("cleanup.wt.block.active");
  if (w.activeState !== "managed_idle")
    return t("cleanup.wt.block.active_unknown");
  if (w.conflictedCount > 0) return t("cleanup.wt.block.conflict");
  if (w.dirtyCount > 0 || w.stagedCount > 0) return t("cleanup.wt.block.dirty");
  if (w.untrackedCount > 0) return t("cleanup.wt.block.untracked");
  const ignoredProtectedCount = w.ignoredProtected.filter(
    (e) => (e.class ?? (e.protected ? "protected" : "unknown")) === "protected"
  ).length;
  const ignoredUnknownCount =
    w.ignoredUnknownCount ??
    w.ignoredProtected.filter((e) => (e.class ?? "unknown") === "unknown")
      .length;
  if (ignoredProtectedCount > 0) return t("cleanup.wt.block.ignored_protected");
  if (ignoredUnknownCount > 0) return t("cleanup.wt.block.ignored_unknown");
  // Verified regenerable ignored build outputs (e.g. fully verified Cargo
  // target tree / node_modules) no longer block after revalidation; the UI
  // still recommends cleaning them first.
  if (w.integration === "suspect") return t("cleanup.wt.block.suspect");
  if (w.integration !== "integrated")
    return t("cleanup.wt.block.not_integrated");
  if (!w.baseRef || !w.head) return t("cleanup.wt.block.base_unknown");
  return null;
}

function worktreePruneBlocker(
  w: WorktreeInfo,
  t: (key: string, vars?: Record<string, string | number>) => string
): string | null {
  if (!w.prunable) return t("cleanup.wt.block.not_prunable");
  if (w.isMain) return t("cleanup.wt.block.main");
  if (w.locked) return t("cleanup.wt.block.locked");
  if (w.outsideRoots) return t("cleanup.wt.block.outside");
  if (w.path.startsWith("/Volumes/") || w.path.startsWith("/net/")) {
    return t("cleanup.wt.block.mount");
  }
  return null;
}

function gitStateTags(
  w: WorktreeInfo,
  t: (key: string, vars?: Record<string, string | number>) => string
) {
  const tags: {
    label: string;
    tone: "neutral" | "live" | "warn" | "bad" | "wait";
  }[] = [];
  if (w.isMain) tags.push({ label: t("cleanup.wt.main"), tone: "neutral" });
  if (w.locked) tags.push({ label: t("cleanup.wt.git.locked"), tone: "warn" });
  if (w.detached)
    tags.push({ label: t("cleanup.wt.git.detached"), tone: "neutral" });
  if (w.prunable)
    tags.push({ label: t("cleanup.wt.git.prunable"), tone: "bad" });
  if (w.dirtyCount > 0)
    tags.push({
      label: t("cleanup.wt.git.dirty", { n: w.dirtyCount }),
      tone: "warn",
    });
  if (w.stagedCount > 0)
    tags.push({
      label: t("cleanup.wt.git.staged", { n: w.stagedCount }),
      tone: "warn",
    });
  if (w.untrackedCount > 0)
    tags.push({
      label: t("cleanup.wt.git.untracked", { n: w.untrackedCount }),
      tone: "warn",
    });
  if (w.conflictedCount > 0)
    tags.push({
      label: t("cleanup.wt.git.conflict", { n: w.conflictedCount }),
      tone: "bad",
    });
  const ignoredProtectedCount = w.ignoredProtected.filter(
    (e) => (e.class ?? (e.protected ? "protected" : "unknown")) === "protected"
  ).length;
  const ignoredUnknownCount =
    w.ignoredUnknownCount ??
    w.ignoredProtected.filter((e) => (e.class ?? "unknown") === "unknown")
      .length;
  if (w.ignoredRegenCount > 0)
    tags.push({
      label: t("cleanup.wt.git.regen", { n: w.ignoredRegenCount }),
      tone: "neutral",
    });
  if (ignoredProtectedCount > 0)
    tags.push({
      label: t("cleanup.wt.git.protected", { n: ignoredProtectedCount }),
      tone: "warn",
    });
  if (ignoredUnknownCount > 0)
    tags.push({
      label: t("cleanup.wt.git.unknown_ignored", { n: ignoredUnknownCount }),
      tone: "warn",
    });
  if (w.building)
    tags.push({ label: t("cleanup.wt.git.building"), tone: "warn" });
  if (w.gitStatusUnknown)
    tags.push({ label: t("cleanup.wt.git.unknown"), tone: "neutral" });
  if (tags.length === 0)
    tags.push({ label: t("cleanup.wt.git.clean"), tone: "live" });
  return tags;
}

export function WorktreesPanel({ compact = false }: { compact?: boolean }) {
  const { t, locale } = useI18n();
  const navigate = useNavigate();
  const scan = useCleanup((s) => s.scan);
  const selected = useCleanup((s) => s.selected);
  const setSelection = useCleanup((s) => s.setSelection);
  const clearSelection = useCleanup((s) => s.clearSelection);
  const createPlan = useCleanup((s) => s.createPlan);
  const planBusy = useCleanup((s) => s.planBusy);
  const planError = useCleanup((s) => s.planError);
  const planDialogOpen = useCleanup((s) => s.planDialogOpen);
  const query = useCleanup((s) => s.worktreeQuery);
  const setQuery = useCleanup((s) => s.setWorktreeQuery);
  const statusFilter = useCleanup((s) => s.worktreeStatus);
  const setStatusFilter = useCleanup((s) => s.setWorktreeStatus);
  const sort = useCleanup((s) => s.worktreeSort);
  const setSort = useCleanup((s) => s.setWorktreeSort);
  const expandedRepos = useCleanup((s) => s.expandedRepos);
  const toggleRepoExpanded = useCleanup((s) => s.toggleRepoExpanded);
  const inspectorId = useCleanup((s) => s.inspectorWorktreeId);
  const setInspector = useCleanup((s) => s.setInspectorWorktree);
  const mode = useCleanup((s) => s.worktreeMode);
  const setMode = useCleanup((s) => s.setWorktreeMode);
  const refreshRepo = useCleanup((s) => s.refreshRepo);
  const refreshProject = useCleanup((s) => s.refreshProject);
  const refreshing = useCleanup((s) => s.refreshing);
  const scanning = useCleanup((s) => s.status?.state === "running");

  const [revealError, setRevealError] = useState<string | null>(null);
  const [showAll, setShowAll] = useState(false);
  const snapshotUsable =
    !!scan && !scan.historical && !scan.stale && !refreshing && !scanning;
  const worktrees = useMemo(() => scan?.worktrees ?? [], [scan]);
  const linkedWorktrees = useMemo(
    () => worktrees.filter((w) => !w.isMain),
    [worktrees]
  );
  const mainWorktrees = useMemo(
    () => worktrees.filter((w) => w.isMain),
    [worktrees]
  );
  const candidateBytes = useMemo(() => {
    const map = new Map<string, number>();
    for (const p of scan?.projects ?? []) {
      for (const row of cleanableRows(p)) {
        if (row.candidateId) map.set(row.candidateId, row.reclaimableBytes);
      }
      for (const asset of p.assets ?? []) {
        if (asset.cleanable && asset.scope === "project") {
          map.set(asset.id, asset.reclaimableBytes);
        }
      }
    }
    return map;
  }, [scan]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const base = showAll ? worktrees : linkedWorktrees;
    let list = base.filter((w) => {
      if (q) {
        const hay =
          `${w.name} ${w.path} ${w.branch ?? ""} ${w.repoName}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      if (statusFilter === "all") return true;
      if (statusFilter === "protected")
        return w.protectedReasons.length > 0 || w.outsideRoots || !w.accessible;
      if (statusFilter === "building") return w.building;
      if (statusFilter === "cleanable") return w.buildCandidates > 0;
      if (statusFilter === "removable")
        return !w.isMain && !worktreeRemovalBlocker(w, t);
      if (statusFilter === "preclean") {
        const protectedCount = w.ignoredProtected.filter(
          (e) =>
            (e.class ?? (e.protected ? "protected" : "unknown")) === "protected"
        ).length;
        return (
          w.ignoredRegenCount > 0 &&
          protectedCount === 0 &&
          (w.ignoredUnknownCount ?? 0) === 0 &&
          w.buildCandidates > 0
        );
      }
      if (statusFilter === "unknown_ignored")
        return (
          (w.ignoredUnknownCount ?? 0) > 0 ||
          w.ignoredProtected.some((e) => e.class === "unknown")
        );
      return w.integration === statusFilter;
    });
    if (sort === "name") {
      list = [...list].sort((a, b) => a.name.localeCompare(b.name));
    } else {
      list = [...list].sort(
        (a, b) => b.totalBytes - a.totalBytes || a.name.localeCompare(b.name)
      );
    }
    return list;
  }, [worktrees, linkedWorktrees, showAll, query, statusFilter, sort, t]);

  const groups = useMemo(() => {
    const map = new Map<
      string,
      { repoRoot: string; repoName: string; items: WorktreeInfo[] }
    >();
    for (const w of filtered) {
      const g = map.get(w.repoRoot) ?? {
        repoRoot: w.repoRoot,
        repoName: w.repoName,
        items: [],
      };
      g.items.push(w);
      map.set(w.repoRoot, g);
    }
    return Array.from(map.values()).sort((a, b) =>
      a.repoName.localeCompare(b.repoName)
    );
  }, [filtered]);

  const selectableIdsFor = (w: WorktreeInfo): string[] => {
    if (!snapshotUsable) return [];
    if (mode === "clean") {
      const p = findProjectById(scan, w.projectId);
      return candidateIdsForProject(p);
    }
    if (mode === "remove") {
      return worktreeRemovalBlocker(w, t) ? [] : [`wt:${w.id}`];
    }
    return worktreePruneBlocker(w, t) ? [] : [`wtp:${w.id}`];
  };

  const selectedWorktrees = worktrees.filter((w) => {
    if (mode === "clean") {
      const p = findProjectById(scan, w.projectId);
      return candidateIdsForProject(p).some((id) => selected.has(id));
    }
    const id = mode === "remove" ? `wt:${w.id}` : `wtp:${w.id}`;
    return selected.has(id);
  });
  const hiddenSelected = selectedWorktrees.filter(
    (w) => !filtered.some((f) => f.id === w.id)
  );
  const selectedBytes =
    mode === "remove"
      ? selectedWorktrees.reduce((sum, w) => sum + w.totalBytes, 0)
      : mode === "clean"
        ? Array.from(selected).reduce(
            (sum, id) => sum + (candidateBytes.get(id) ?? 0),
            0
          )
        : 0;

  const toggleWorktree = (w: WorktreeInfo, checked: boolean) => {
    const ids = selectableIdsFor(w);
    if (ids.length === 0) return;
    setSelection(ids, checked);
  };

  const allSelectedIds = filtered.flatMap((w) => selectableIdsFor(w));
  const allExpanded =
    groups.length > 0 &&
    groups.every((g) => expandedRepos[g.repoRoot] !== false);

  const inspector = worktrees.find((w) => w.id === inspectorId) ?? null;
  const inspectorProject = inspector
    ? findProjectById(scan, inspector.projectId)
    : null;

  const openRust = (projectId: string | null) => {
    if (!projectId) return;
    navigate(`/cleanup/dev/rust?project=${encodeURIComponent(projectId)}`);
  };

  if (worktrees.length === 0) {
    return (
      <div className="mx-auto max-w-[1320px] px-5 py-10">
        <div className="mx-auto flex max-w-[480px] flex-col items-center gap-3 text-center">
          <h3 className="text-base font-semibold">{t("cleanup.wt.empty")}</h3>
          <p className="text-sm text-text-secondary">
            {t("cleanup.wt.empty_desc")}
          </p>
          <Button
            kind="primary"
            onClick={() => void useCleanup.getState().startScan()}
          >
            <RefreshCw className="size-3.5" />
            {t("cleanup.refresh")}
          </Button>
        </div>
      </div>
    );
  }

  return (
    <div className="flex min-h-0 flex-1">
      <div className="flex min-w-0 flex-1 flex-col">
        <div className="min-h-0 flex-1 overflow-y-auto px-5">
          <div className="mx-auto max-w-[1320px] pb-6 pt-3">
            {!compact && (
              <div className="mb-3">
                <h2 className="text-[17px] font-semibold">
                  {t("cleanup.wt.title")}
                </h2>
                <p className="mt-0.5 text-xs text-text-secondary">
                  {t("cleanup.wt.subtitle")}
                </p>
              </div>
            )}
            <div className="flex flex-wrap items-center gap-2">
              <div className="relative min-w-[200px] flex-1">
                <Search className="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-text-muted" />
                <input
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder={t("cleanup.wt.search")}
                  aria-label={t("cleanup.wt.search")}
                  className="h-8 w-full rounded-md border border-border-strong bg-card pl-8 pr-2 text-sm outline-none focus:border-accent"
                />
              </div>
              <select
                aria-label={t("cleanup.wt.col.integration")}
                value={statusFilter}
                onChange={(e) => setStatusFilter(e.target.value)}
                className="h-8 rounded-md border border-border-strong bg-card px-2 text-sm"
              >
                <option value="all">{t("cleanup.wt.status.all")}</option>
                <option value="removable">
                  {t("cleanup.wt.filter.removable")}
                </option>
                <option value="preclean">
                  {t("cleanup.wt.filter.preclean")}
                </option>
                <option value="unknown_ignored">
                  {t("cleanup.wt.filter.unknown_ignored")}
                </option>
                <option value="integrated">
                  {t("cleanup.wt.status.integrated")}
                </option>
                <option value="suspect">
                  {t("cleanup.wt.status.suspect")}
                </option>
                <option value="unmerged">
                  {t("cleanup.wt.status.unmerged")}
                </option>
                <option value="unknown">
                  {t("cleanup.wt.status.unknown")}
                </option>
                <option value="protected">
                  {t("cleanup.wt.status.protected")}
                </option>
                <option value="cleanable">
                  {t("cleanup.dev.status.cleanable")}
                </option>
                <option value="building">
                  {t("cleanup.dev.status.building")}
                </option>
              </select>
              <select
                aria-label={t("cleanup.dev.filter.sort_label")}
                value={sort}
                onChange={(e) => setSort(e.target.value as "size" | "name")}
                className="h-8 rounded-md border border-border-strong bg-card px-2 text-sm"
              >
                <option value="size">{t("cleanup.wt.sort.size")}</option>
                <option value="name">{t("cleanup.wt.sort.name")}</option>
              </select>
              <Button
                kind="ghost"
                onClick={() => {
                  for (const g of groups)
                    toggleRepoExpanded(g.repoRoot, !allExpanded);
                }}
              >
                {allExpanded
                  ? t("cleanup.wt.collapse_all")
                  : t("cleanup.wt.expand_all")}
              </Button>
            </div>
            <div className="mt-2 flex flex-wrap items-center gap-2 rounded-lg border border-border bg-card px-3 py-2">
              <span className="text-xs font-medium">
                {t("cleanup.wt.mode_label")}
              </span>
              {(
                [
                  ["clean", "cleanup.wt.mode.clean"],
                  ["remove", "cleanup.wt.mode.remove"],
                  ["prune", "cleanup.wt.mode.prune"],
                ] as const
              ).map(([value, key]) => (
                <button
                  key={value}
                  type="button"
                  aria-pressed={mode === value}
                  onClick={() => setMode(value)}
                  className={cn(
                    "rounded-md border px-2.5 py-1 text-xs",
                    mode === value
                      ? value === "remove"
                        ? "border-error/60 bg-error/10 font-medium text-error"
                        : "border-accent bg-selected font-medium text-text-primary"
                      : "border-border bg-card text-text-secondary hover:bg-hover"
                  )}
                >
                  {t(key)}
                </button>
              ))}
              <span className="w-full text-[11px] text-text-secondary">
                {mode === "clean"
                  ? t("cleanup.wt.mode_desc.clean")
                  : mode === "remove"
                    ? t("cleanup.wt.mode_desc.remove")
                    : t("cleanup.wt.mode_desc.prune")}
              </span>
            </div>
            {mode === "remove" && (
              <Notice tone="warn">
                <span className="text-xs">
                  {t("cleanup.wt.remove_warning")}
                </span>
              </Notice>
            )}
            {mode === "prune" && (
              <Notice tone="warn">
                <span className="text-xs">{t("cleanup.wt.prune_warning")}</span>
              </Notice>
            )}
            <div className="mt-2 flex flex-wrap items-center gap-2 text-xs">
              <button
                type="button"
                aria-pressed={!showAll}
                onClick={() => setShowAll((v) => !v)}
                className={cn(
                  "rounded-md border px-2 py-1",
                  !showAll
                    ? "border-accent bg-selected font-medium"
                    : "border-border bg-card text-text-secondary hover:bg-hover"
                )}
              >
                {t("cleanup.wt.scope.linked", { n: linkedWorktrees.length })}
              </button>
              <button
                type="button"
                aria-pressed={showAll}
                onClick={() => setShowAll((v) => !v)}
                className={cn(
                  "rounded-md border px-2 py-1",
                  showAll
                    ? "border-accent bg-selected font-medium"
                    : "border-border bg-card text-text-secondary hover:bg-hover"
                )}
              >
                {t("cleanup.wt.scope.all", {
                  linked: linkedWorktrees.length,
                  main: mainWorktrees.length,
                })}
              </button>
            </div>
            <div className="mt-2 flex flex-wrap items-center gap-x-4 gap-y-1 text-xs text-text-secondary">
              <span>
                {t("cleanup.wt.metrics.repos", {
                  n: new Set(worktrees.map((w) => w.repositoryId || w.repoRoot))
                    .size,
                })}
              </span>
              <span>
                {t("cleanup.wt.metrics.linked", { n: linkedWorktrees.length })}
              </span>
              <span className="text-text-primary">
                {t("cleanup.wt.metrics.removable", {
                  n: linkedWorktrees.filter(
                    (w) => !worktreeRemovalBlocker(w, t)
                  ).length,
                })}
              </span>
              <span>
                {t("cleanup.wt.metrics.preclean", {
                  n: linkedWorktrees.filter(
                    (w) =>
                      w.ignoredRegenCount > 0 &&
                      w.ignoredProtected.every(
                        (e) =>
                          (e.class ??
                            (e.protected ? "protected" : "unknown")) !==
                          "protected"
                      ) &&
                      (w.ignoredUnknownCount ?? 0) === 0 &&
                      w.buildCandidates > 0
                  ).length,
                })}
              </span>
              <span>
                {t("cleanup.wt.metrics.protected", {
                  n: linkedWorktrees.filter(
                    (w) =>
                      w.ignoredProtected.some(
                        (e) =>
                          (e.class ??
                            (e.protected ? "protected" : "unknown")) ===
                          "protected"
                      ) || w.locked
                  ).length,
                })}
              </span>
              <span>
                {t("cleanup.wt.metrics.review", {
                  n: linkedWorktrees.filter(
                    (w) =>
                      (w.ignoredUnknownCount ?? 0) > 0 ||
                      w.integration === "unknown" ||
                      w.integration === "suspect"
                  ).length,
                })}
              </span>
              <span>
                {t("cleanup.wt.metrics.prunable", {
                  n: worktrees.filter((w) => w.prunable).length,
                })}
              </span>
              <span className="text-text-muted">
                {t("cleanup.wt.metrics.size", {
                  total: formatBytes(
                    linkedWorktrees.reduce((s, w) => s + w.totalBytes, 0)
                  ),
                  cleanable: formatBytes(
                    linkedWorktrees.reduce(
                      (s, w) => s + w.buildCleanableBytes,
                      0
                    )
                  ),
                })}
              </span>
            </div>
            <div className="mt-3 overflow-x-auto rounded-lg border border-border bg-card">
              <table className="w-full min-w-[820px] border-collapse text-sm">
                <thead>
                  <tr className="border-b border-border bg-card-secondary text-xs text-text-secondary">
                    <th className="w-9 px-3 py-2 text-left">
                      <Checkbox
                        checked={
                          allSelectedIds.length > 0 &&
                          allSelectedIds.every((id) => selected.has(id))
                        }
                        indeterminate={
                          allSelectedIds.some((id) => selected.has(id)) &&
                          !allSelectedIds.every((id) => selected.has(id))
                        }
                        disabled={allSelectedIds.length === 0}
                        label={t("cleanup.wt.select_all_visible")}
                        onChange={(checked) =>
                          setSelection(allSelectedIds, checked)
                        }
                      />
                    </th>
                    <th className="px-2 py-2 text-left font-medium">
                      {t("cleanup.wt.col.worktree")}
                    </th>
                    <th className="px-2 py-2 text-right font-medium">
                      {t("cleanup.wt.col.total")}
                    </th>
                    <th className="px-2 py-2 text-right font-medium">
                      {t("cleanup.wt.col.build")}
                    </th>
                    <th className="px-2 py-2 text-left font-medium">
                      {t("cleanup.wt.col.git")}
                    </th>
                    <th className="px-2 py-2 text-left font-medium">
                      {t("cleanup.wt.col.integration")}
                    </th>
                    <th className="px-3 py-2 text-left font-medium">
                      {t("cleanup.wt.col.action")}
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {groups.map((group) => {
                    const open = expandedRepos[group.repoRoot] !== false;
                    const groupTotal = group.items.reduce(
                      (s, w) => s + w.totalBytes,
                      0
                    );
                    const groupCleanable = group.items.reduce(
                      (s, w) => s + w.buildCleanableBytes,
                      0
                    );
                    const groupIds = group.items.flatMap((w) =>
                      selectableIdsFor(w)
                    );
                    const groupSel = groupIds.filter((id) => selected.has(id));
                    return (
                      <RepoGroup
                        key={group.repoRoot}
                        open={open}
                        repoName={group.repoName}
                        count={group.items.length}
                        total={groupTotal}
                        cleanable={groupCleanable}
                        groupIds={groupIds}
                        groupSelected={groupSel}
                        onToggleOpen={() => toggleRepoExpanded(group.repoRoot)}
                        onToggleGroup={(checked) =>
                          setSelection(groupIds, checked)
                        }
                        onRefresh={() => void refreshRepo(group.repoRoot)}
                        refreshBusy={refreshing === "repo"}
                        refreshDisabled={!scan || scanning || !!refreshing}
                      >
                        {group.items.map((w) => {
                          const ids = selectableIdsFor(w);
                          const eligible = ids.length > 0;
                          const checked =
                            eligible && ids.every((id) => selected.has(id));
                          const indeterminate =
                            eligible &&
                            ids.some((id) => selected.has(id)) &&
                            !checked;
                          const tags = gitStateTags(w, t);
                          const actionBlocker =
                            mode === "remove"
                              ? worktreeRemovalBlocker(w, t)
                              : mode === "prune"
                                ? worktreePruneBlocker(w, t)
                                : null;
                          return (
                            <tr
                              key={w.id}
                              className={cn(
                                "border-b border-border align-top last:border-b-0 hover:bg-hover/60",
                                inspectorId === w.id && "bg-selected/60"
                              )}
                            >
                              <td className="px-3 py-2">
                                <Checkbox
                                  checked={checked}
                                  indeterminate={indeterminate}
                                  disabled={!eligible}
                                  label={`${t("cleanup.wt.col.worktree")} ${w.repoName}/${w.name}`}
                                  title={
                                    eligible
                                      ? mode === "remove"
                                        ? t("cleanup.wt.action.remove", {
                                            name: w.name,
                                          })
                                        : mode === "prune"
                                          ? t("cleanup.wt.action.prune", {
                                              name: w.name,
                                            })
                                          : t("cleanup.wt.action.clean_build")
                                      : (actionBlocker ??
                                        localizeBackendText(
                                          w.protectedReasons[0] ??
                                            t("cleanup.wt.action.readonly"),
                                          locale
                                        ))
                                  }
                                  onChange={(next) => toggleWorktree(w, next)}
                                />
                              </td>
                              <td className="px-2 py-2">
                                <div className="flex items-center gap-1">
                                  <button
                                    type="button"
                                    onClick={() => setInspector(w.id)}
                                    className="text-left font-medium hover:underline"
                                  >
                                    {w.name}
                                  </button>
                                  {!w.isMain && w.projectId && (
                                    <button
                                      type="button"
                                      aria-label={t(
                                        "cleanup.wt.refresh_worktree",
                                        { name: w.name }
                                      )}
                                      title={
                                        snapshotUsable
                                          ? t("cleanup.wt.refresh_worktree", {
                                              name: w.name,
                                            })
                                          : t("cleanup.snapshot.readonly_tip")
                                      }
                                      disabled={!snapshotUsable || !w.projectId}
                                      onClick={(e) => {
                                        e.stopPropagation();
                                        if (w.projectId) {
                                          void refreshProject(w.projectId);
                                        }
                                      }}
                                      className="rounded p-0.5 text-text-muted hover:bg-hover hover:text-text-primary disabled:opacity-40"
                                    >
                                      <RefreshCw
                                        className={cn(
                                          "size-3",
                                          refreshing === "project" &&
                                            "animate-spin"
                                        )}
                                        aria-hidden="true"
                                      />
                                    </button>
                                  )}
                                </div>
                                <div className="break-all font-mono text-[11px] text-text-muted">
                                  {w.branch ??
                                    (w.detached ? "detached HEAD" : "—")}
                                  {w.head ? ` · ${w.head.slice(0, 7)}` : ""}
                                </div>
                                <div
                                  className="max-w-[240px] truncate text-[11px] text-text-muted"
                                  title={w.path}
                                >
                                  {w.path}
                                </div>
                              </td>
                              <td className="whitespace-nowrap px-2 py-2 text-right tabular-nums">
                                {w.outsideRoots || !w.accessible
                                  ? "—"
                                  : formatBytes(w.totalBytes)}
                              </td>
                              <td className="whitespace-nowrap px-2 py-2 text-right tabular-nums">
                                {w.outsideRoots || !w.accessible
                                  ? "—"
                                  : formatBytes(w.buildBytes)}
                              </td>
                              <td className="px-2 py-2">
                                <div className="flex flex-wrap gap-1">
                                  {tags.map((tag, i) => (
                                    <Tag key={i} tone={tag.tone}>
                                      {tag.label}
                                    </Tag>
                                  ))}
                                </div>
                              </td>
                              <td className="px-2 py-2">
                                <Tag tone={integrationTone(w.integration)}>
                                  {t(`cleanup.wt.status.${w.integration}`)}
                                </Tag>
                              </td>
                              <td className="max-w-[220px] px-3 py-2 text-xs">
                                {eligible ? (
                                  <button
                                    type="button"
                                    className="text-left text-text-primary hover:underline"
                                    onClick={() => setInspector(w.id)}
                                  >
                                    {mode === "remove"
                                      ? t("cleanup.wt.action.remove", {
                                          name: w.name,
                                        })
                                      : mode === "prune"
                                        ? t("cleanup.wt.action.prune", {
                                            name: w.name,
                                          })
                                        : t("cleanup.wt.action.clean_build")}
                                    <div className="text-text-muted">
                                      {mode === "remove"
                                        ? formatBytes(w.totalBytes)
                                        : mode === "prune"
                                          ? t("cleanup.wt.action.prune_size")
                                          : formatBytes(w.buildCleanableBytes)}
                                    </div>
                                  </button>
                                ) : actionBlocker ? (
                                  <span className="text-text-secondary">
                                    {actionBlocker}
                                  </span>
                                ) : w.protectedReasons[0] ? (
                                  <span
                                    className="text-text-secondary"
                                    title={w.protectedReasons
                                      .map((r) =>
                                        localizeBackendText(r, locale)
                                      )
                                      .join("; ")}
                                  >
                                    {localizeBackendText(
                                      w.protectedReasons[0],
                                      locale
                                    )}
                                  </span>
                                ) : (
                                  <span className="text-text-muted">
                                    {t("cleanup.wt.action.readonly")}
                                  </span>
                                )}
                              </td>
                            </tr>
                          );
                        })}
                      </RepoGroup>
                    );
                  })}
                </tbody>
              </table>
            </div>
          </div>
        </div>
        {(selected.size > 0 || planError) && (
          <div className="flex-none border-t border-border bg-bg px-5 py-2.5">
            <div className="mx-auto flex max-w-[1320px] flex-wrap items-center gap-2">
              {hiddenSelected.length > 0 && (
                <span className="text-xs text-warning">
                  {t("cleanup.wt.hidden_selected", {
                    n: hiddenSelected.length,
                  })}{" "}
                  <button
                    type="button"
                    className="underline"
                    onClick={() =>
                      setSelection(
                        hiddenSelected.flatMap((w) => selectableIdsFor(w)),
                        false
                      )
                    }
                  >
                    {t("cleanup.dev.cancel_hidden")}
                  </button>
                </span>
              )}
              <span className="text-sm text-text-secondary">
                {selectedWorktrees.length > 0
                  ? mode === "remove"
                    ? t("cleanup.wt.selected_remove", {
                        n: selectedWorktrees.length,
                        bytes: formatBytes(selectedBytes),
                      })
                    : mode === "prune"
                      ? t("cleanup.wt.selected_prune", {
                          n: selectedWorktrees.length,
                        })
                      : t("cleanup.wt.selected_summary", {
                          n: selected.size,
                          bytes: formatBytes(selectedBytes),
                        })
                  : mode === "clean"
                    ? t("cleanup.wt.mode_desc.clean")
                    : mode === "remove"
                      ? t("cleanup.wt.no_remove_selection")
                      : t("cleanup.wt.no_prune_selection")}
              </span>
              <div className="ml-auto flex flex-wrap items-center gap-2">
                {planError && !planDialogOpen && (
                  <span className="text-xs text-error" role="alert">
                    {t(`cleanup.error.${planError.code}`, planError.message)}
                  </span>
                )}
                <Button
                  kind="ghost"
                  disabled={selected.size === 0}
                  onClick={clearSelection}
                >
                  {t("cleanup.dev.clear_selection")}
                </Button>
                <Button
                  kind="primary"
                  busy={planBusy}
                  disabled={selected.size === 0 || !snapshotUsable}
                  onClick={() => void createPlan()}
                >
                  {mode === "remove"
                    ? t("cleanup.wt.generate_remove_plan", {
                        n: selectedWorktrees.length,
                      })
                    : mode === "prune"
                      ? t("cleanup.wt.generate_prune_plan", {
                          n: selectedWorktrees.length,
                        })
                      : t("cleanup.wt.generate_plan")}
                </Button>
              </div>
            </div>
          </div>
        )}
      </div>
      {inspector && (
        <Inspector
          title={inspector.name}
          subtitle={inspector.path}
          onClose={() => setInspector(null)}
        >
          <InspectorSection title={t("cleanup.wt.detail.repo")}>
            <dl className="grid grid-cols-[110px_minmax(0,1fr)] gap-x-3 gap-y-1.5 text-xs">
              <Row
                label={t("cleanup.wt.detail.repo")}
                value={inspector.repoName}
              />
              <Row
                label={t("cleanup.wt.detail.branch")}
                value={inspector.branch ?? "—"}
              />
              <Row
                label={t("cleanup.wt.detail.head")}
                value={inspector.head ?? "—"}
                mono
              />
              <Row
                label={t("cleanup.wt.detail.main")}
                value={
                  inspector.isMain
                    ? t("cleanup.wt.detail.yes")
                    : t("cleanup.wt.detail.no")
                }
              />
              {inspector.locked && (
                <Row
                  label={t("cleanup.wt.detail.locked")}
                  value={inspector.lockedReason ?? t("cleanup.wt.detail.yes")}
                />
              )}
              <Row
                label={t("cleanup.wt.col.integration")}
                value={t(`cleanup.wt.status.${inspector.integration}`)}
              />
              <Row
                label={t("cleanup.wt.detail.evidence")}
                value={localizeBackendText(
                  inspector.integrationEvidence,
                  locale
                )}
              />
              <Row
                label={t("cleanup.wt.detail.changes")}
                value={t("cleanup.wt.detail.changes_value", {
                  dirty: inspector.dirtyCount,
                  staged: inspector.stagedCount,
                  untracked: inspector.untrackedCount,
                })}
              />
              <Row
                label={t("cleanup.wt.detail.activity")}
                value={
                  inspector.activeState === "active"
                    ? t("cleanup.wt.active.active", {
                        agent: inspector.activeAgent,
                      })
                    : inspector.activeState === "managed_idle"
                      ? t("cleanup.wt.active.managed_idle")
                      : t("cleanup.wt.active.unknown")
                }
              />
              <Row
                label={t("cleanup.wt.detail.active_state")}
                value={t("cleanup.wt.detail.external_unknown")}
              />
              <Row
                label={t("cleanup.wt.detail.size")}
                value={`${formatBytes(inspector.totalBytes)} (${t("cleanup.wt.detail.build")} ${formatBytes(inspector.buildBytes)} · ${t("cleanup.wt.detail.source")} ${formatBytes(inspector.sourceBytes)} · ${t("cleanup.wt.detail.other")} ${formatBytes(inspector.otherBytes)})`}
              />
              <Row
                label={t("cleanup.wt.detail.cleanable")}
                value={formatBytes(inspector.buildCleanableBytes)}
              />
              {inspector.protectedReasons.length > 0 && (
                <Row
                  label={t("cleanup.wt.detail.reasons")}
                  value={inspector.protectedReasons
                    .map((r) => localizeBackendText(r, locale))
                    .join("; ")}
                />
              )}
            </dl>
          </InspectorSection>
          <InspectorSection title={t("cleanup.wt.detail.protected_files")}>
            {inspector.ignoredRegenCount > 0 && (
              <div className="mb-2 flex items-start gap-2 text-xs">
                <RefreshCw
                  className="mt-0.5 size-3.5 flex-none text-text-secondary"
                  aria-hidden="true"
                />
                <div className="min-w-0 flex-1">
                  <div className="font-medium">
                    {t("cleanup.wt.detail.regen_ignored", {
                      n: inspector.ignoredRegenCount,
                    })}
                  </div>
                  <div className="text-text-muted">
                    {t("cleanup.wt.detail.regen_ignored_desc")}
                  </div>
                </div>
              </div>
            )}
            {inspector.ignoredProtected.length === 0 ? (
              inspector.ignoredRegenCount === 0 ? (
                <span className="text-xs text-text-muted">
                  {t("cleanup.wt.detail.protected_none")}
                </span>
              ) : null
            ) : (
              <ul className="space-y-1 text-xs">
                {inspector.ignoredProtected.map((entry) => {
                  const cls =
                    entry.class ?? (entry.protected ? "protected" : "unknown");
                  return (
                    <li key={entry.path} className="flex items-start gap-2">
                      <Shield
                        className={cn(
                          "mt-0.5 size-3.5 flex-none",
                          cls === "protected" ? "text-warning" : "text-error"
                        )}
                        aria-hidden="true"
                      />
                      <div className="min-w-0 flex-1">
                        <div className="break-all font-mono">{entry.path}</div>
                        <div className="text-text-muted">
                          {t(
                            cls === "protected"
                              ? "cleanup.wt.class.protected"
                              : "cleanup.wt.class.unknown"
                          )}{" "}
                          · {localizeBackendText(entry.reason ?? "", locale)} ·{" "}
                          {formatBytes(entry.allocatedBytes)}
                        </div>
                      </div>
                    </li>
                  );
                })}
              </ul>
            )}
          </InspectorSection>
          {inspector.outsideRoots && (
            <div className="px-5 pb-3">
              <Notice tone="warn">{t("cleanup.wt.detail.outside")}</Notice>
            </div>
          )}
          {!inspector.accessible && !inspector.outsideRoots && (
            <div className="px-5 pb-3">
              <Notice tone="warn">{t("cleanup.wt.detail.inaccessible")}</Notice>
            </div>
          )}
          <InspectorSection>
            <p className="text-xs text-text-muted">
              {t("cleanup.wt.detail.r2_note")}
            </p>
          </InspectorSection>
          {mode === "remove" && inspector.ignoredRegenCount > 0 && (
            <div className="px-5 pb-3">
              <Notice tone="warn">
                {t("cleanup.wt.remove_preclean_hint")}
              </Notice>
            </div>
          )}
          {mode === "remove" && worktreeRemovalBlocker(inspector, t) && (
            <div className="px-5 pb-3">
              <Notice tone="warn">
                {worktreeRemovalBlocker(inspector, t)}
              </Notice>
            </div>
          )}
          <div className="flex flex-col gap-2 px-5 pb-5">
            {inspector.buildCandidates > 0 && inspector.projectId && (
              <>
                <Button
                  kind="primary"
                  disabled={!snapshotUsable}
                  onClick={() => {
                    setMode("clean");
                    const ids = cleanableRows(inspectorProject)
                      .map((row) => row.candidateId)
                      .filter((id): id is string => Boolean(id));
                    clearSelection();
                    setSelection(ids, true);
                    void createPlan();
                  }}
                >
                  {t("cleanup.wt.detail.clean_build", {
                    bytes: formatBytes(inspector.buildCleanableBytes),
                  })}
                </Button>
                <Button
                  kind="default"
                  onClick={() => {
                    if (inspector.projectId) openRust(inspector.projectId);
                  }}
                >
                  {t("cleanup.wt.open_rust")}
                </Button>
              </>
            )}
            {(() => {
              const blocker = worktreeRemovalBlocker(inspector, t);
              if (mode === "remove" && !blocker) {
                return (
                  <Button
                    kind="danger"
                    disabled={!snapshotUsable}
                    onClick={() => {
                      const id = `wt:${inspector.id}`;
                      clearSelection();
                      setSelection([id], true);
                      void createPlan();
                    }}
                  >
                    {t("cleanup.wt.detail.remove_worktree", {
                      name: inspector.name,
                    })}
                  </Button>
                );
              }
              return null;
            })()}
            <Button
              kind="default"
              onClick={() => {
                setRevealError(null);
                void cleanupApi
                  .revealInFinder(inspector.path)
                  .catch((error) => {
                    setRevealError(cleanupErrorText(error));
                  });
              }}
            >
              <FolderOpen className="size-3.5" />
              {t("cleanup.wt.detail.reveal")}
            </Button>
            {revealError && (
              <Notice tone="bad">
                {t("cleanup.wt.reveal_failed", { msg: revealError })}
              </Notice>
            )}
          </div>
        </Inspector>
      )}
    </div>
  );
}

function Row({
  label,
  value,
  mono = false,
}: {
  label: string;
  value: string;
  mono?: boolean;
}) {
  return (
    <>
      <dt className="text-text-secondary">{label}</dt>
      <dd
        className={cn("min-w-0 [overflow-wrap:anywhere]", mono && "font-mono")}
      >
        {value}
      </dd>
    </>
  );
}

function RepoGroup({
  open,
  repoName,
  count,
  total,
  cleanable,
  groupIds,
  groupSelected,
  onToggleOpen,
  onToggleGroup,
  onRefresh,
  refreshBusy,
  refreshDisabled,
  children,
}: {
  open: boolean;
  repoName: string;
  count: number;
  total: number;
  cleanable: number;
  groupIds: string[];
  groupSelected: string[];
  onToggleOpen: () => void;
  onToggleGroup: (checked: boolean) => void;
  onRefresh: () => void;
  refreshBusy: boolean;
  refreshDisabled: boolean;
  children: React.ReactNode;
}) {
  const { t } = useI18n();
  const all = groupIds.length > 0 && groupSelected.length === groupIds.length;
  const some = groupSelected.length > 0 && !all;
  return (
    <>
      <tr className="border-b border-border bg-card-secondary">
        <td className="px-3 py-2">
          <Checkbox
            checked={all}
            indeterminate={some}
            disabled={groupIds.length === 0}
            label={repoName}
            onChange={onToggleGroup}
          />
        </td>
        <td colSpan={6} className="px-2 py-2">
          <div className="flex flex-wrap items-center gap-2">
            <button
              type="button"
              onClick={onToggleOpen}
              aria-expanded={open}
              className="flex items-center gap-1 text-left font-medium"
            >
              {open ? (
                <ChevronDown className="size-3.5" aria-hidden="true" />
              ) : (
                <ChevronRight className="size-3.5" aria-hidden="true" />
              )}
              {repoName}
            </button>
            <span className="text-xs text-text-muted">
              {t("cleanup.wt.repo_summary", {
                count,
                total: formatBytes(total),
                cleanable: formatBytes(cleanable),
              })}
            </span>
            <button
              type="button"
              aria-label={t("cleanup.wt.refresh_repo", { name: repoName })}
              title={t("cleanup.wt.refresh_repo", { name: repoName })}
              disabled={refreshDisabled || refreshBusy}
              onClick={(e) => {
                e.stopPropagation();
                onRefresh();
              }}
              className="rounded p-0.5 text-text-muted hover:bg-hover hover:text-text-primary disabled:opacity-40"
            >
              <RefreshCw
                className={cn("size-3", refreshBusy && "animate-spin")}
                aria-hidden="true"
              />
            </button>
          </div>
        </td>
      </tr>
      {open && children}
    </>
  );
}
