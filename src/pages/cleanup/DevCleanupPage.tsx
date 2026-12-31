import { useEffect, useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import {
  Brush,
  ChevronRight,
  FolderOpen,
  RefreshCw,
  Shield,
} from "lucide-react";
import { Button, Inspector, InspectorSection, Tag } from "@/components/ui";
import { Checkbox } from "@/components/cleanup/Bits";
import {
  CleanupPageShell,
  DetailRow,
  EmptyState,
  IconBadge,
  PageHeader,
  ScanStrip,
  ScanningView,
  SelectionBar,
  SummaryBar,
  Toolbar,
  SearchInput,
} from "@/components/cleanup/r8";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import {
  formatBytes,
  localizeBackendText,
  projectKindLabel,
  relativeTime,
} from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import { useCleanup } from "@/store/cleanup";
import {
  assetsForProject,
  candidateBytesForProject,
  candidateIdsForProject,
  type Project,
} from "@/types/cleanup";
import { projectStatusTone } from "@/components/cleanup/Bits";
import { useSnapshotReadiness } from "@/components/cleanup/Snapshot";
import { WorktreesPanel } from "./WorktreesPanel";
import { GlobalCachesPanel } from "./GlobalCachesPanel";
import { cn } from "@/lib/utils";

const PAGE_SIZE = 100;

type SortKey = "cleanable" | "name" | "activity" | "size";

function statusLabelKey(status: Project["status"]): string {
  switch (status) {
    case "cleanable":
      return "cleanup.r8.dev.statusReady";
    case "building":
      return "cleanup.r8.dev.statusBuilding";
    case "protected":
      return "cleanup.r8.dev.statusProtected";
    case "unknown":
      return "cleanup.r8.dev.statusUnknown";
    case "analyzing":
      return "cleanup.r8.dev.statusAnalyzing";
    default:
      return "cleanup.r8.dev.statusIdle";
  }
}

function typeLabel(project: Project, locale: string): string {
  const kinds = project.kinds.filter((k) => k !== "git" && k !== "other");
  if (kinds.length > 0)
    return kinds.map((k) => projectKindLabel(k, locale)).join(" · ");
  if (project.kinds.includes("git")) return "Git";
  return projectKindLabel("other", locale);
}

function projectSubtitle(project: Project, t: (key: string) => string): string {
  if (project.cleanableCount > 0) {
    const rustCleanable =
      project.rust &&
      project.rust.cleanableCount + project.rust.profileCleanableCount > 0;
    const assets = (project.assets ?? []).filter((a) => a.cleanable);
    if (rustCleanable || assets.some((a) => a.kind.includes("rust"))) {
      return t("cleanup.r8.dev.regenFiles");
    }
    return t("cleanup.r8.dev.regenDeps");
  }
  const status = t(statusLabelKey(project.status));
  const reason = project.protectedReasons[0];
  return reason ? `${status}` : status;
}

export function DevCleanupPage() {
  const { t, locale } = useI18n();
  const navigate = useNavigate();
  const settings = useCleanup((s) => s.settings);
  const status = useCleanup((s) => s.status);
  const scan = useCleanup((s) => s.scan);
  const scanError = useCleanup((s) => s.scanError);
  const selected = useCleanup((s) => s.selected);
  const devTab = useCleanup((s) => s.devTab);
  const setDevTab = useCleanup((s) => s.setDevTab);
  const inspectorId = useCleanup((s) => s.inspectorProjectId);
  const setInspector = useCleanup((s) => s.setInspectorProject);
  const planBusy = useCleanup((s) => s.planBusy);
  const planError = useCleanup((s) => s.planError);
  const planDialogOpen = useCleanup((s) => s.planDialogOpen);
  const startScan = useCleanup((s) => s.startScan);
  const cancelScan = useCleanup((s) => s.cancelScan);
  const setSelection = useCleanup((s) => s.setSelection);
  const createPlan = useCleanup((s) => s.createPlan);
  const addProtectionsBatch = useCleanup((s) => s.addProtectionsBatch);
  const { snapshotUsable, scanning, stale, historical } =
    useSnapshotReadiness();

  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<SortKey>("cleanable");
  const [page, setPage] = useState(0);
  const [cancelRequested, setCancelRequested] = useState(false);
  const [protectBusy, setProtectBusy] = useState(false);

  const projects = useMemo(() => scan?.projects ?? [], [scan]);
  const roots = settings?.devRoots ?? [];
  const customRoots = roots.length > 0;

  useEffect(() => {
    if (!scanning) setCancelRequested(false);
  }, [scanning]);

  useEffect(() => {
    setPage(0);
  }, [query, sort, devTab]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list = projects.filter((p) => {
      if (!q) return true;
      return `${p.name} ${p.path}`.toLowerCase().includes(q);
    });
    const activity = (p: Project) => p.activityMs ?? -1;
    switch (sort) {
      case "name":
        return [...list].sort((a, b) => a.name.localeCompare(b.name));
      case "activity":
        return [...list].sort(
          (a, b) => activity(b) - activity(a) || a.name.localeCompare(b.name)
        );
      case "size":
        return [...list].sort(
          (a, b) => b.totalBytes - a.totalBytes || a.name.localeCompare(b.name)
        );
      default:
        return [...list].sort(
          (a, b) =>
            b.cleanableBytes - a.cleanableBytes || a.name.localeCompare(b.name)
        );
    }
  }, [projects, query, sort]);

  const maxPage = Math.max(0, Math.ceil(filtered.length / PAGE_SIZE) - 1);
  const safePage = Math.min(page, maxPage);
  const paged = filtered.slice(
    safePage * PAGE_SIZE,
    safePage * PAGE_SIZE + PAGE_SIZE
  );

  const candidateBytes = useMemo(() => {
    const map = new Map<string, number>();
    for (const project of projects) {
      for (const [id, bytes] of candidateBytesForProject(project)) {
        map.set(id, bytes);
      }
    }
    return map;
  }, [projects]);

  const allSelectableIds = useMemo(() => {
    const ids: string[] = [];
    for (const project of projects)
      ids.push(...candidateIdsForProject(project));
    return ids;
  }, [projects]);

  const effectiveSelectedIds = useMemo(
    () => allSelectableIds.filter((id) => selected.has(id)),
    [allSelectableIds, selected]
  );
  const selectedBytes = effectiveSelectedIds.reduce(
    (sum, id) => sum + (candidateBytes.get(id) ?? 0),
    0
  );

  const visibleProjectIds = useMemo(
    () => new Set(filtered.map((p) => p.id)),
    [filtered]
  );
  const hiddenSelectedCount = useMemo(() => {
    let count = 0;
    for (const project of projects) {
      if (visibleProjectIds.has(project.id)) continue;
      for (const id of candidateIdsForProject(project)) {
        if (selected.has(id)) count += 1;
      }
    }
    return count;
  }, [projects, visibleProjectIds, selected]);

  // Prune stale selection ids after a rescan (candidate ids may disappear).
  useEffect(() => {
    if (!scan || scanning) return;
    const valid = new Set(allSelectableIds);
    const staleIds = [...selected].filter(
      (id) => !valid.has(id) && !id.startsWith("wt") && !id.startsWith("wtp")
    );
    if (staleIds.length > 0) {
      // Only prune ids that look like project candidates and are not caches /
      // worktrees; cache candidate ids are handled by the caches tab.
      const cacheIds = new Set(
        (scan.globalCaches ?? [])
          .map((c) => c.candidateId)
          .filter((v): v is string => !!v)
      );
      const toDrop = staleIds.filter((id) => !cacheIds.has(id));
      if (toDrop.length > 0) setSelection(toDrop, false);
    }
  }, [scan, scanning, allSelectableIds, selected, setSelection]);

  const inspectorProject = projects.find((p) => p.id === inspectorId) ?? null;
  const inspectorAssets = assetsForProject(inspectorProject);

  const pageSelectableIds = paged.flatMap((p) => candidateIdsForProject(p));
  const pageSelectedCount = pageSelectableIds.filter((id) =>
    selected.has(id)
  ).length;
  const allPageSelected =
    pageSelectableIds.length > 0 &&
    pageSelectedCount === pageSelectableIds.length;

  const doStartScan = () => {
    setCancelRequested(false);
    void startScan();
  };

  const doCancel = () => {
    setCancelRequested(true);
    void cancelScan();
  };

  const protectProject = async (project: Project) => {
    setProtectBusy(true);
    const note = t("cleanup.dev.bulk_protect_note");
    const result = await addProtectionsBatch([
      { kind: "path", value: project.path, note },
    ]);
    setProtectBusy(false);
    if (result.failed) {
      toast(
        "error",
        t(
          `cleanup.error.${result.failed.code}`,
          localizeBackendText(result.failed.message, locale)
        )
      );
    } else if (result.duplicates > 0) {
      toast(
        "success",
        t("cleanup.dev.protect_done_dup", {
          added: result.added,
          duplicates: result.duplicates,
        })
      );
    } else {
      toast("success", t("cleanup.dev.protect_done", { n: result.added }));
    }
  };

  const reveal = (path: string) => {
    void cleanupApi
      .revealInFinder(path)
      .catch(() => toast("error", t("cleanup.smart.revealFailed")));
  };

  const phaseText = (() => {
    const phase = status?.phase ?? "starting";
    const key = `cleanup.scan_phase.${phase}`;
    const label = t(key, "");
    if (label) return label;
    return t("cleanup.scanning");
  })();

  const scanningDetail = status
    ? t("cleanup.scan_projects", { n: status.projectsFound })
    : undefined;

  const headerActions =
    scan || scanning ? (
      <Button kind="default" disabled={scanning} onClick={doStartScan}>
        <RefreshCw className="size-3.5" aria-hidden />
        {t("cleanup.r8.rescan")}
      </Button>
    ) : undefined;

  if (scanning && !scan) {
    return (
      <CleanupPageShell>
        <PageHeader title={t("cleanup.r8.dev.title")} />
        {scanError ? (
          <div className="cleanup-notice" role="alert">
            {localizeBackendText(scanError, locale)}
          </div>
        ) : null}
        <ScanningView
          title={t("cleanup.r8.scanMacTitle")}
          phase={phaseText}
          detail={scanningDetail}
          cancelLabel={t("cleanup.r8.stop")}
          cancellingLabel={t("cleanup.r8.stopping")}
          cancelRequested={cancelRequested}
          onCancel={doCancel}
          footnote={t("cleanup.r8.scanFootNote")}
        />
      </CleanupPageShell>
    );
  }

  if (!scan && !scanning) {
    return (
      <CleanupPageShell>
        <PageHeader title={t("cleanup.r8.dev.title")} actions={headerActions} />
        {scanError ? (
          <div className="cleanup-notice" role="alert">
            {localizeBackendText(scanError, locale)}
          </div>
        ) : null}
        <EmptyState
          icon={Brush}
          title={t("cleanup.r8.dev.title")}
          description={t("cleanup.r8.dev.emptyDesc")}
          actionLabel={t("cleanup.r8.scan")}
          onAction={doStartScan}
          footnote={t("cleanup.r8.scanDefaultHintProjects")}
        />
      </CleanupPageShell>
    );
  }

  const tabBar = (
    <div className="mb-4 flex flex-wrap items-center gap-3">
      <div
        className="cleanup-tabbar"
        role="group"
        aria-label={t("cleanup.r8.dev.title")}
      >
        {(
          [
            ["projects", "cleanup.r8.dev.tabProjects"],
            ["worktrees", "cleanup.r8.dev.tabWorktrees"],
            ["caches", "cleanup.r8.dev.tabCaches"],
          ] as const
        ).map(([value, key]) => (
          <button
            key={value}
            type="button"
            aria-pressed={devTab === value}
            onClick={() => setDevTab(value)}
          >
            {t(key)}
          </button>
        ))}
      </div>
      <span className="text-xs text-text-secondary">
        {devTab === "worktrees"
          ? t("cleanup.r8.dev.tabWorktreesHint")
          : devTab === "caches"
            ? t("cleanup.r8.dev.tabCachesHint")
            : customRoots
              ? t("cleanup.r8.settings.customDevRoots")
              : t("cleanup.r8.dev.autoFound")}
      </span>
    </div>
  );

  const staleBanner =
    stale || historical ? (
      <div className="cleanup-notice items-center" role="status">
        <span className="flex-1">{t("cleanup.r8.dev.snapshotStale")}</span>
        <Button
          kind="default"
          className="!h-7"
          disabled={scanning}
          onClick={doStartScan}
        >
          {t("cleanup.r8.rescan")}
        </Button>
      </div>
    ) : null;

  const statusBanner = (
    <>
      {scanError ? (
        <div className="cleanup-notice" role="alert">
          {localizeBackendText(scanError, locale)}
        </div>
      ) : null}
      {scanning ? (
        <ScanStrip
          text={phaseText}
          detail={scanningDetail}
          cancelLabel={t("cleanup.r8.stop")}
          cancellingLabel={t("cleanup.r8.stopping")}
          cancelRequested={cancelRequested}
          onCancel={doCancel}
        />
      ) : null}
      {staleBanner}
      {scan?.incomplete ? (
        <div className="cleanup-notice" role="status">
          {t("cleanup.r8.scanPartial")}
          {scan.errors.permissionDenied > 0
            ? ` · ${t("cleanup.scan_denied", {
                n: scan.errors.permissionDenied,
              })}`
            : ""}
        </div>
      ) : null}
      {planError && !planDialogOpen ? (
        <div className="cleanup-notice" role="alert">
          {t(`cleanup.error.${planError.code}`, planError.message)}
        </div>
      ) : null}
    </>
  );

  if (devTab === "worktrees") {
    return (
      <CleanupPageShell>
        <PageHeader title={t("cleanup.r8.dev.title")} actions={headerActions} />
        {tabBar}
        {statusBanner}
        {scan ? (
          <WorktreesPanel compact showSnapshotNotice={false} />
        ) : (
          <EmptyState
            icon={Brush}
            title={t("cleanup.r8.dev.emptyWorktrees")}
            description={t("cleanup.r8.dev.tabWorktreesHint")}
            actionLabel={t("cleanup.r8.scan")}
            onAction={doStartScan}
            busy={scanning}
          />
        )}
      </CleanupPageShell>
    );
  }

  if (devTab === "caches") {
    return (
      <CleanupPageShell>
        <PageHeader title={t("cleanup.r8.dev.title")} actions={headerActions} />
        {tabBar}
        {statusBanner}
        {scan ? (
          <GlobalCachesPanel showSnapshotNotice={false} />
        ) : (
          <EmptyState
            icon={Brush}
            title={t("cleanup.r8.dev.emptyCaches")}
            description={t("cleanup.r8.dev.tabCachesHint")}
            actionLabel={t("cleanup.r8.scan")}
            onAction={doStartScan}
            busy={scanning}
          />
        )}
      </CleanupPageShell>
    );
  }

  // Projects tab
  const totals = scan?.totals;

  return (
    <>
      <CleanupPageShell
        footer={
          scan && filtered.length > 0 ? (
            <SelectionBar
              selectedText={t("cleanup.r8.selected", {
                n: effectiveSelectedIds.length,
                size: formatBytes(selectedBytes),
              })}
              hint={
                hiddenSelectedCount > 0
                  ? `${t("cleanup.r8.hiddenSelected", {
                      n: hiddenSelectedCount,
                    })} · ${t("cleanup.r8.dev.selectedHint")}`
                  : t("cleanup.r8.dev.selectedHint")
              }
              onClear={() => setSelection(effectiveSelectedIds, false)}
              clearLabel={t("cleanup.r8.clearSelection")}
              actionLabel={t("cleanup.r8.cleanSelected")}
              onAction={() => void createPlan(effectiveSelectedIds)}
              busy={planBusy}
              disabled={effectiveSelectedIds.length === 0 || !snapshotUsable}
              danger
            />
          ) : undefined
        }
      >
        <PageHeader title={t("cleanup.r8.dev.title")} actions={headerActions} />
        {tabBar}
        {statusBanner}

        {scan ? (
          <>
            <SummaryBar
              main={formatBytes(totals?.cleanableBytes ?? 0)}
              label={t("cleanup.r8.dev.cleanableLabel")}
              parts={[
                {
                  value: String(projects.length),
                  label: t("cleanup.r8.dev.projectsLabel"),
                },
                {
                  value: formatBytes(totals?.totalBytes ?? 0),
                  label: t("cleanup.r8.dev.projectSize"),
                },
                {
                  value: String(totals?.protectedProjects ?? 0),
                  label: t("cleanup.r8.dev.protectedCount"),
                },
              ]}
              icon={Brush}
              tone="violet"
            />

            <Toolbar>
              <SearchInput
                value={query}
                onChange={setQuery}
                placeholder={t("cleanup.r8.searchProject")}
              />
              <select
                className="cleanup-select"
                aria-label={t("cleanup.r8.sortSize")}
                value={sort}
                onChange={(e) => setSort(e.target.value as SortKey)}
              >
                <option value="cleanable">
                  {t("cleanup.dev.sort.cleanable")}
                </option>
                <option value="size">{t("cleanup.r8.sortSize")}</option>
                <option value="activity">{t("cleanup.r8.sortActivity")}</option>
                <option value="name">{t("cleanup.r8.sortName")}</option>
              </select>
              <span className="ml-auto" />
            </Toolbar>

            {filtered.length === 0 ? (
              <div className="cleanup-panel px-6 py-12 text-center">
                <div className="text-sm font-medium">
                  {projects.length === 0
                    ? t("cleanup.r8.noActionNow")
                    : t("cleanup.r8.noMatch")}
                </div>
              </div>
            ) : (
              <div className="cleanup-panel overflow-x-auto">
                <div className="cleanup-line-row cleanup-line-head !grid-cols-[20px_minmax(160px,1fr)_110px_100px_110px_18px] max-[720px]:!grid-cols-[20px_minmax(120px,1fr)_100px_18px]">
                  <Checkbox
                    checked={allPageSelected}
                    indeterminate={pageSelectedCount > 0 && !allPageSelected}
                    disabled={pageSelectableIds.length === 0 || !snapshotUsable}
                    label={t("cleanup.r8.dev.colProject")}
                    onChange={(checked) =>
                      setSelection(pageSelectableIds, checked)
                    }
                  />
                  <span>{t("cleanup.r8.dev.colProject")}</span>
                  <span className="cleanup-col-hide">
                    {t("cleanup.r8.dev.colKind")}
                  </span>
                  <span className="cleanup-col-hide">
                    {t("cleanup.r8.dev.colActivity")}
                  </span>
                  <span className="cleanup-num">
                    {t("cleanup.r8.dev.colCleanable")}
                  </span>
                  <span />
                </div>
                {paged.map((project) => {
                  const ids = candidateIdsForProject(project);
                  const selectable =
                    ids.length > 0 && snapshotUsable && !stale && !historical;
                  const selectedHere = ids.filter((id) => selected.has(id));
                  const checked =
                    ids.length > 0 && selectedHere.length === ids.length;
                  const activity = relativeTime(project.activityMs, locale);
                  const isOpen = inspectorId === project.id;
                  return (
                    <div
                      key={project.id}
                      onClick={() => setInspector(isOpen ? null : project.id)}
                      className={cn(
                        "cleanup-line-row !grid-cols-[20px_minmax(160px,1fr)_110px_100px_110px_18px] max-[720px]:!grid-cols-[20px_minmax(120px,1fr)_100px_18px]",
                        isOpen && "!bg-selected"
                      )}
                    >
                      <Checkbox
                        checked={checked}
                        indeterminate={selectedHere.length > 0 && !checked}
                        disabled={!selectable}
                        label={project.name}
                        onChange={(next) => setSelection(ids, next)}
                      />
                      <button
                        type="button"
                        onClick={(e) => {
                          e.stopPropagation();
                          setInspector(isOpen ? null : project.id);
                        }}
                        className="flex min-w-0 items-center gap-3 text-left"
                      >
                        <IconBadge
                          icon={FolderOpen}
                          tone={
                            project.status === "protected" ? "amber" : "blue"
                          }
                          className="!size-8 !rounded-lg"
                        />
                        <div className="min-w-0">
                          <div
                            className="truncate text-[13px] font-semibold"
                            title={project.path}
                          >
                            {project.name}
                          </div>
                          <div className="mt-0.5 flex items-center gap-1.5">
                            <span className="truncate text-[11px] text-text-secondary">
                              {projectSubtitle(project, t)}
                            </span>
                            {project.status !== "cleanable" &&
                            project.status !== "idle" ? (
                              <Tag tone={projectStatusTone(project.status)}>
                                {t(statusLabelKey(project.status))}
                              </Tag>
                            ) : null}
                          </div>
                        </div>
                      </button>
                      <span className="cleanup-col-hide truncate text-xs text-text-secondary">
                        {typeLabel(project, locale)}
                      </span>
                      <span className="cleanup-col-hide truncate text-xs text-text-secondary">
                        {activity ?? t("cleanup.unknown")}
                      </span>
                      <span className="cleanup-num text-[13px] font-semibold">
                        {project.cleanableBytes > 0
                          ? formatBytes(project.cleanableBytes)
                          : "—"}
                      </span>
                      <ChevronRight
                        className="size-4 text-text-muted"
                        aria-hidden
                      />
                    </div>
                  );
                })}
              </div>
            )}

            {filtered.length > PAGE_SIZE ? (
              <div className="mt-3 flex items-center justify-end gap-2 text-xs text-text-secondary">
                <span>
                  {t("cleanup.dev.filters.count", {
                    from: safePage * PAGE_SIZE + 1,
                    to: Math.min(filtered.length, (safePage + 1) * PAGE_SIZE),
                    total: filtered.length,
                  })}
                </span>
                <Button
                  kind="default"
                  disabled={safePage === 0}
                  onClick={() => setPage((p) => Math.max(0, p - 1))}
                >
                  {t("cleanup.dev.prev")}
                </Button>
                <span>
                  {t("cleanup.dev.page", {
                    page: safePage + 1,
                    pages: maxPage + 1,
                  })}
                </span>
                <Button
                  kind="default"
                  disabled={safePage >= maxPage}
                  onClick={() => setPage((p) => Math.min(maxPage, p + 1))}
                >
                  {t("cleanup.dev.next")}
                </Button>
              </div>
            ) : null}
          </>
        ) : null}
      </CleanupPageShell>

      {inspectorProject ? (
        <Inspector
          title={inspectorProject.name}
          subtitle={inspectorProject.path}
          onClose={() => setInspector(null)}
          actions={
            <Button
              kind="ghost"
              className="!h-7"
              onClick={() => reveal(inspectorProject.path)}
            >
              {t("cleanup.r8.reveal")}
            </Button>
          }
        >
          <InspectorSection>
            <div className="grid grid-cols-2 gap-3">
              <div>
                <div className="text-[11px] text-text-secondary">
                  {t("cleanup.r8.dev.cleanableLabel")}
                </div>
                <div className="mt-0.5 text-[22px] font-semibold tabular-nums">
                  {formatBytes(inspectorProject.cleanableBytes)}
                </div>
              </div>
              <div>
                <div className="text-[11px] text-text-secondary">
                  {t("cleanup.r8.dev.projectSizeLabel")}
                </div>
                <div className="mt-0.5 text-[22px] font-semibold tabular-nums">
                  {formatBytes(inspectorProject.totalBytes)}
                </div>
              </div>
            </div>
            <div className="mt-1 flex flex-wrap gap-1.5">
              <Tag tone={projectStatusTone(inspectorProject.status)}>
                {t(statusLabelKey(inspectorProject.status))}
              </Tag>
              <Tag tone="neutral">{typeLabel(inspectorProject, locale)}</Tag>
              {inspectorProject.activityMs ? (
                <Tag tone="neutral">
                  {relativeTime(inspectorProject.activityMs, locale)}
                </Tag>
              ) : null}
            </div>
          </InspectorSection>

          <InspectorSection title={t("cleanup.r8.dev.afterClean")}>
            <div className="rounded-md bg-card-secondary px-3 py-2.5 text-xs leading-relaxed text-text-secondary">
              {t("cleanup.r8.dev.afterCleanDesc")}
            </div>
          </InspectorSection>

          <InspectorSection title={t("cleanup.dev.inspector.components")}>
            <DetailRow
              label={t("cleanup.r8.dev.buildOutput")}
              value={formatBytes(inspectorProject.buildBytes)}
            />
            <DetailRow
              label={t("cleanup.r8.dev.dependencies")}
              value={formatBytes(inspectorProject.depsBytes)}
            />
            <DetailRow
              label={t("cleanup.dev.inspector.source")}
              value={formatBytes(inspectorProject.sourceBytes)}
            />
            <DetailRow
              label={t("cleanup.r8.dev.otherFiles")}
              value={formatBytes(inspectorProject.otherBytes)}
            />
          </InspectorSection>

          {inspectorProject.protectedReasons.length > 0 ||
          inspectorProject.statusReasons.length > 0 ? (
            <InspectorSection title={t("cleanup.r8.dev.protectedWhy")}>
              <ul className="list-disc space-y-1 pl-4 text-xs text-text-secondary">
                {[
                  ...inspectorProject.protectedReasons,
                  ...inspectorProject.statusReasons,
                ].map((reason, i) => (
                  <li key={i} className="[overflow-wrap:anywhere]">
                    {localizeBackendText(reason, locale)}
                  </li>
                ))}
              </ul>
            </InspectorSection>
          ) : null}

          {inspectorAssets.length > 0 ? (
            <InspectorSection title={t("cleanup.dev.inspector.assets")}>
              <div className="space-y-2">
                {inspectorAssets.map((asset) => (
                  <div
                    key={asset.id}
                    className="flex items-start gap-2 rounded-md border border-border px-2.5 py-2 text-xs"
                  >
                    <div className="mt-0.5">
                      <Checkbox
                        checked={selected.has(asset.id)}
                        disabled={!asset.cleanable || !snapshotUsable || stale}
                        label={asset.displayName}
                        onChange={(checked) =>
                          setSelection([asset.id], checked)
                        }
                      />
                    </div>
                    <span className="min-w-0 flex-1">
                      <span className="flex items-center justify-between gap-2">
                        <span className="truncate font-medium">
                          {asset.displayName}
                        </span>
                        <span className="flex-none tabular-nums text-text-secondary">
                          {formatBytes(asset.reclaimableBytes)}
                        </span>
                      </span>
                      <span className="mt-0.5 block truncate text-[11px] text-text-muted">
                        {asset.path}
                      </span>
                    </span>
                  </div>
                ))}
              </div>
            </InspectorSection>
          ) : null}

          <InspectorSection>
            <div className="flex flex-col gap-2">
              {inspectorProject.rust ? (
                <Button
                  kind="primary"
                  onClick={() =>
                    navigate(
                      `/cleanup/dev/rust?project=${encodeURIComponent(
                        inspectorProject.id
                      )}`
                    )
                  }
                >
                  {t("cleanup.r8.dev.viewFiles")}
                </Button>
              ) : null}
              <Button
                kind="default"
                busy={protectBusy}
                disabled={!snapshotUsable || stale}
                onClick={() => void protectProject(inspectorProject)}
              >
                <Shield className="size-3.5" aria-hidden />
                {t("cleanup.r8.dev.protect")}
              </Button>
            </div>
          </InspectorSection>
        </Inspector>
      ) : null}
    </>
  );
}

export default DevCleanupPage;
