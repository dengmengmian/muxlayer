import { useEffect, useMemo, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { FolderOpen, FolderPlus, RefreshCw, Shield, X } from "lucide-react";
import {
  Button,
  Inspector,
  InspectorSection,
  Loading,
  Notice,
  Segmented,
  Tag,
} from "@/components/ui";
import { toast } from "@/components/common/Toast";
import { cleanupApi, cleanupErrorText } from "@/lib/cleanupApi";
import {
  formatBytes,
  formatElapsed,
  formatDateTime,
  localizeBackendText,
  projectKindLabel,
  refreshScopeLabel,
  relativeTime,
} from "@/lib/cleanupFormat";
import { useI18n } from "@/lib/i18n";
import { useCleanup } from "@/store/cleanup";
import { cn } from "@/lib/utils";
import {
  assetsForProject,
  candidateBytesForProject,
  candidateIdsForProject,
  formatAssetKindLabel,
  type Project,
  type ProjectKind,
} from "@/types/cleanup";
import {
  Checkbox,
  StatCard,
  projectStatusTone,
} from "@/components/cleanup/Bits";
import {
  SnapshotNotice,
  useSnapshotReadiness,
} from "@/components/cleanup/Snapshot";
import { WorktreesPanel } from "./WorktreesPanel";
import { GlobalCachesPanel } from "./GlobalCachesPanel";

const PAGE_SIZE = 100;

export function DevCleanupPage() {
  const { t, locale } = useI18n();
  const navigate = useNavigate();
  const settings = useCleanup((s) => s.settings);
  const settingsError = useCleanup((s) => s.settingsError);
  const status = useCleanup((s) => s.status);
  const scan = useCleanup((s) => s.scan);
  const partialScan = useCleanup((s) => s.partialScan);
  const scanError = useCleanup((s) => s.scanError);
  const scanLoading = useCleanup((s) => s.scanLoading);
  const refreshing = useCleanup((s) => s.refreshing);
  const refreshProject = useCleanup((s) => s.refreshProject);
  const refreshRoot = useCleanup((s) => s.refreshRoot);
  const selected = useCleanup((s) => s.selected);
  const devFilters = useCleanup((s) => s.devFilters);
  const setDevFilters = useCleanup((s) => s.setDevFilters);
  const devTab = useCleanup((s) => s.devTab);
  const setDevTab = useCleanup((s) => s.setDevTab);
  const inspectorId = useCleanup((s) => s.inspectorProjectId);
  const setInspector = useCleanup((s) => s.setInspectorProject);
  const planBusy = useCleanup((s) => s.planBusy);
  const planError = useCleanup((s) => s.planError);
  const planDialogOpen = useCleanup((s) => s.planDialogOpen);
  const saveDevRoots = useCleanup((s) => s.saveDevRoots);
  const startScan = useCleanup((s) => s.startScan);
  const cancelScan = useCleanup((s) => s.cancelScan);
  const setSelection = useCleanup((s) => s.setSelection);
  const createPlan = useCleanup((s) => s.createPlan);
  const setDevScrollTop = useCleanup((s) => s.setDevScrollTop);
  const addProtectionsBatch = useCleanup((s) => s.addProtectionsBatch);

  const [pickerError, setPickerError] = useState<string | null>(null);
  const [manualOpen, setManualOpen] = useState(false);
  const [manualPath, setManualPath] = useState("");
  const [rootBusy, setRootBusy] = useState(false);
  const [cancelRequested, setCancelRequested] = useState(false);
  const [page, setPage] = useState(0);
  const [protectBusy, setProtectBusy] = useState(false);
  const scrollRef = useRef<HTMLDivElement>(null);

  const roots = settings?.devRoots ?? [];
  const hasRoots = roots.length > 0;
  const scanning = status?.state === "running";
  const viewingPartial =
    scanning && partialScan !== null && partialScan.projects.length > 0;
  const projects = useMemo(
    () => (viewingPartial ? partialScan.projects : (scan?.projects ?? [])),
    [viewingPartial, partialScan, scan]
  );
  const { snapshotUsable } = useSnapshotReadiness();

  useEffect(() => {
    if (scanning) setCancelRequested(false);
  }, [scanning]);

  // Restore the project list scroll position when returning from the Rust page.
  useEffect(() => {
    const el = scrollRef.current;
    if (!el || !scan) return;
    const saved = useCleanup.getState().devScrollTop;
    if (saved > 0) el.scrollTop = saved;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [scan?.scanId]);

  useEffect(() => {
    setPage(0);
  }, [
    devFilters.query,
    devFilters.kind,
    devFilters.status,
    devFilters.sort,
    devFilters.onlyCleanable,
    devFilters.onlyProtected,
  ]);

  const candidateBytes = useMemo(() => {
    const map = new Map<string, number>();
    for (const project of projects) {
      for (const [id, bytes] of candidateBytesForProject(project)) {
        map.set(id, bytes);
      }
    }
    return map;
  }, [projects]);

  const filtered = useMemo(() => {
    const q = devFilters.query.trim().toLowerCase();
    let list = projects.filter((project) => {
      if (q) {
        const hay =
          `${project.name} ${project.path} ${project.repo ?? ""} ${project.branch ?? ""}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      if (
        devFilters.kind !== "all" &&
        !project.kinds.includes(devFilters.kind as ProjectKind)
      ) {
        return false;
      }
      if (devFilters.status === "all") {
        // no-op
      } else if (devFilters.status === "cleanable") {
        if (project.status !== "cleanable") return false;
      } else if (project.status !== devFilters.status) {
        return false;
      }
      if (
        devFilters.onlyCleanable &&
        candidateIdsForProject(project).length === 0
      )
        return false;
      if (
        devFilters.onlyProtected &&
        project.status !== "protected" &&
        project.protectedReasons.length === 0
      ) {
        return false;
      }
      return true;
    });
    const act = (p: Project) => p.activityMs ?? -1;
    switch (devFilters.sort) {
      case "build":
        list = [...list].sort(
          (a, b) => b.buildBytes - a.buildBytes || a.name.localeCompare(b.name)
        );
        break;
      case "cleanable":
        list = [...list].sort(
          (a, b) =>
            b.cleanableBytes - a.cleanableBytes || a.name.localeCompare(b.name)
        );
        break;
      case "name":
        list = [...list].sort((a, b) => a.name.localeCompare(b.name));
        break;
      case "activity":
        list = [...list].sort(
          (a, b) => act(b) - act(a) || a.name.localeCompare(b.name)
        );
        break;
      default:
        list = [...list].sort(
          (a, b) => b.totalBytes - a.totalBytes || a.name.localeCompare(b.name)
        );
    }
    return list;
  }, [projects, devFilters]);

  const maxPage = Math.max(0, Math.ceil(filtered.length / PAGE_SIZE) - 1);
  const safePage = Math.min(page, maxPage);
  const paged = filtered.slice(
    safePage * PAGE_SIZE,
    safePage * PAGE_SIZE + PAGE_SIZE
  );

  const effectiveSelectedIds = useMemo(() => {
    const ids = new Set<string>();
    for (const project of projects) {
      for (const id of candidateIdsForProject(project)) {
        if (selected.has(id)) ids.add(id);
      }
    }
    return Array.from(ids);
  }, [projects, selected]);

  const hiddenSelection = useMemo(() => {
    if (effectiveSelectedIds.length === 0)
      return { projects: 0, ids: [] as string[] };
    const visibleIds = new Set(filtered.map((p) => p.id));
    const ids: string[] = [];
    let projectCount = 0;
    for (const project of projects) {
      if (visibleIds.has(project.id)) continue;
      const list = candidateIdsForProject(project).filter((id) =>
        selected.has(id)
      );
      if (list.length > 0) {
        projectCount += 1;
        ids.push(...list);
      }
    }
    return { projects: projectCount, ids };
  }, [projects, filtered, selected, effectiveSelectedIds]);

  const selectedProjects = useMemo(
    () =>
      projects.filter((project) =>
        candidateIdsForProject(project).some((id) => selected.has(id))
      ),
    [projects, selected]
  );
  const selectedBytes = useMemo(() => {
    let sum = 0;
    for (const id of effectiveSelectedIds) sum += candidateBytes.get(id) ?? 0;
    return sum;
  }, [effectiveSelectedIds, candidateBytes]);
  const unavailableCount = useMemo(
    () => projects.filter((p) => candidateIdsForProject(p).length === 0).length,
    [projects]
  );
  const eligibleCount = useMemo(
    () => filtered.filter((p) => candidateIdsForProject(p).length > 0).length,
    [filtered]
  );
  const visibleSelectableIds = useMemo(() => {
    const ids = new Set<string>();
    for (const project of filtered) {
      for (const id of candidateIdsForProject(project)) ids.add(id);
    }
    return Array.from(ids);
  }, [filtered]);
  const visibleSelectedCount = visibleSelectableIds.reduce(
    (count, id) => count + (selected.has(id) ? 1 : 0),
    0
  );
  const allVisibleSelected =
    visibleSelectableIds.length > 0 &&
    visibleSelectedCount === visibleSelectableIds.length;

  const inspectorProject = projects.find((p) => p.id === inspectorId) ?? null;
  const inspectorAssets = assetsForProject(inspectorProject);

  const addRootViaPicker = async () => {
    setPickerError(null);
    setRootBusy(true);
    try {
      const picked = await cleanupApi.pickFolder();
      if (picked) {
        const ok = await saveDevRoots([...roots, picked]);
        if (ok) setManualOpen(false);
      }
    } catch (error) {
      setPickerError(cleanupErrorText(error));
      setManualOpen(true);
    } finally {
      setRootBusy(false);
    }
  };

  const addRootManual = async () => {
    const value = manualPath.trim();
    if (!value) return;
    setRootBusy(true);
    const ok = await saveDevRoots([...roots, value]);
    setRootBusy(false);
    if (ok) {
      setManualPath("");
      setManualOpen(false);
    }
  };

  const removeRoot = async (path: string) => {
    setRootBusy(true);
    await saveDevRoots(roots.filter((r) => r !== path));
    setRootBusy(false);
  };

  const protectSelected = async () => {
    if (selectedProjects.length === 0 || !snapshotUsable) return;
    setProtectBusy(true);
    const note = t("cleanup.dev.bulk_protect_note");
    const result = await addProtectionsBatch(
      selectedProjects.map((project) => ({
        kind: "path",
        value: project.path,
        note,
      }))
    );
    setProtectBusy(false);
    if (result.failed) {
      const message = t(
        `cleanup.error.${result.failed.code}`,
        localizeBackendText(result.failed.message, locale)
      );
      toast("error", t("cleanup.dev.protect_failed", { msg: message }));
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

  const phaseKey = (phase: string) => t(`cleanup.scan_phase.${phase}`, phase);

  const scanningBar = scanning ? (
    <div className="rounded-lg border border-border bg-card px-3.5 py-2.5">
      <div className="flex flex-wrap items-center gap-2 text-sm">
        <RefreshCw
          className="size-3.5 animate-spin text-text-secondary"
          aria-hidden="true"
        />
        <span className="font-medium">
          {t("cleanup.scanning")} · {phaseKey(status?.phase ?? "starting")}
        </span>
        <span className="text-xs text-text-secondary">
          {t("cleanup.scan_entries", { n: status?.entriesScanned ?? 0 })} ·{" "}
          {t("cleanup.scan_projects", { n: status?.projectsFound ?? 0 })}
          {viewingPartial &&
            ` · ${t("cleanup.scan_partial_ready", { n: projects.length })}`}
          {(status?.permissionDenied ?? 0) > 0 &&
            ` · ${t("cleanup.scan_denied", { n: status?.permissionDenied ?? 0 })}`}
        </span>
        <div className="ml-auto">
          <Button
            kind="danger"
            disabled={cancelRequested}
            onClick={() => {
              setCancelRequested(true);
              void cancelScan();
            }}
          >
            {cancelRequested
              ? t("cleanup.scan_cancelling")
              : t("cleanup.scan_cancel")}
          </Button>
        </div>
      </div>
      <div className="mt-2 h-1.5 w-full overflow-hidden rounded-full bg-hover">
        <div className="h-full w-1/3 animate-pulse rounded-full bg-accent" />
      </div>
    </div>
  ) : null;

  const scanErrorNotice = scanError ? (
    <Notice
      tone="bad"
      action={
        <Button
          kind="ghost"
          onClick={() => useCleanup.getState().clearScanError()}
        >
          {t("cleanup.close")}
        </Button>
      }
    >
      {localizeBackendText(scanError, locale)}
    </Notice>
  ) : null;

  const incompleteNotice =
    scan?.incomplete && scan.state === "completed" ? (
      <Notice tone="warn">
        <div className="text-xs">{t("cleanup.scan_incomplete")}</div>
        <div className="mt-1 text-[11px] text-text-secondary">
          {t("cleanup.scan_denied", { n: scan.errors.permissionDenied })}
          {scan.errors.metadataFailed > 0 &&
            ` · ${t("cleanup.snapshot.meta.metadata_failed", {
              n: scan.errors.metadataFailed,
            })}`}
          {scan.errors.notFound > 0 &&
            ` · ${t("cleanup.snapshot.meta.not_found", {
              n: scan.errors.notFound,
            })}`}
          {scan.errors.other > 0 &&
            ` · ${t("cleanup.snapshot.meta.other", {
              n: scan.errors.other,
            })}`}
        </div>
        {scan.errors.samples.length > 0 && (
          <details className="mt-1 text-[11px]">
            <summary className="cursor-pointer text-text-secondary">
              {t("cleanup.scan_errors_more", {
                n: Math.max(0, scan.errors.samples.length - 3),
              })}
            </summary>
            <ul className="mt-1 space-y-0.5">
              {scan.errors.samples.slice(0, 8).map((sample, idx) => (
                <li key={idx} className="break-all font-mono text-text-muted">
                  {sample.path ? `${sample.path} — ` : ""}
                  {localizeBackendText(sample.message, locale)}
                </li>
              ))}
            </ul>
          </details>
        )}
      </Notice>
    ) : null;

  const rootBar = (
    <div className="flex min-w-0 flex-wrap items-center gap-2">
      <span className="flex-none text-xs text-text-secondary">
        {t("cleanup.dev.roots")}
      </span>
      {roots.map((root) => (
        <span
          key={root}
          className="flex max-w-full min-w-0 items-center gap-1 rounded-md border border-border bg-card px-2 py-1 font-mono text-xs"
        >
          <span className="max-w-[320px] truncate" title={root}>
            {root}
          </span>
          <button
            type="button"
            aria-label={t("cleanup.dev.refresh_root", { path: root })}
            title={
              scanning || refreshing || !scan
                ? t("cleanup.dev.refresh_root_disabled")
                : t("cleanup.dev.refresh_root", { path: root })
            }
            disabled={
              scanning ||
              rootBusy ||
              !!refreshing ||
              !scan ||
              scan.historical ||
              scan.stale
            }
            onClick={() => void refreshRoot(root)}
            className="flex-none rounded p-0.5 text-text-muted hover:bg-hover hover:text-text-primary disabled:opacity-40"
          >
            <RefreshCw
              className={cn("size-3", refreshing === "root" && "animate-spin")}
              aria-hidden="true"
            />
          </button>
          <button
            type="button"
            aria-label={t("cleanup.dev.remove_root", { path: root })}
            title={t("cleanup.dev.remove_root", { path: root })}
            disabled={rootBusy || scanning}
            onClick={() => void removeRoot(root)}
            className="flex-none rounded p-0.5 text-text-muted hover:bg-hover hover:text-text-primary disabled:opacity-40"
          >
            <X className="size-3" aria-hidden="true" />
          </button>
        </span>
      ))}
      <Button
        kind="ghost"
        busy={rootBusy}
        disabled={scanning || rootBusy}
        onClick={() => void addRootViaPicker()}
      >
        <FolderPlus className="size-3.5" />
        {t("cleanup.dev.add_root_hint")}
      </Button>
      <Button
        kind="ghost"
        disabled={scanning || rootBusy}
        onClick={() => setManualOpen((v) => !v)}
      >
        {t("cleanup.dev.manual_path")}
      </Button>
      <span className="text-xs text-text-muted">
        {status?.startedAtMs
          ? t("cleanup.last_scan", {
              time: formatDateTime(status.startedAtMs, locale),
            })
          : t("cleanup.not_scanned")}
      </span>
      {(manualOpen || pickerError) && (
        <div className="flex w-full flex-wrap items-center gap-2 pt-1">
          <input
            value={manualPath}
            onChange={(e) => setManualPath(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") void addRootManual();
            }}
            placeholder={t("cleanup.dev.path_placeholder")}
            aria-label={t("cleanup.settings.add_path")}
            className="h-8 min-w-[240px] flex-1 rounded-md border border-border-strong bg-card px-2 font-mono text-xs outline-none focus:border-accent"
          />
          <Button
            kind="primary"
            busy={rootBusy}
            disabled={!manualPath.trim() || scanning}
            onClick={() => void addRootManual()}
          >
            {t("cleanup.dev.path_confirm")}
          </Button>
        </div>
      )}
      {pickerError && (
        <div className="w-full text-xs text-error">
          {t("cleanup.dev.picker_failed", { msg: pickerError })}
        </div>
      )}
    </div>
  );

  const summaryCards = (
    <div className="grid grid-cols-2 gap-2 lg:grid-cols-4">
      <StatCard
        label={t("cleanup.dev.stat.projects")}
        value={String(scan?.totals.projects ?? 0)}
        hint={t("cleanup.dev.stat.projects_hint", {
          n: roots.filter((r) => r).length,
        })}
      />
      <StatCard
        label={t("cleanup.dev.stat.total")}
        value={formatBytes(scan?.totals.totalBytes ?? 0)}
        hint={t("cleanup.dev.stat.total_hint")}
      />
      <StatCard
        label={t("cleanup.dev.stat.cleanable")}
        value={formatBytes(scan?.totals.cleanableBytes ?? 0)}
        hint={t("cleanup.dev.stat.cleanable_hint")}
      />
      <StatCard
        label={t("cleanup.dev.stat.state")}
        value={`${scan?.totals.buildingProjects ?? 0} / ${scan?.totals.protectedProjects ?? 0}`}
        hint={t("cleanup.dev.stat.state_hint", {
          building: scan?.totals.buildingProjects ?? 0,
          protected: scan?.totals.protectedProjects ?? 0,
        })}
      />
    </div>
  );

  if (!hasRoots) {
    return (
      <div className="flex min-h-0 flex-1 flex-col overflow-y-auto">
        <div className="mx-auto w-full max-w-[1320px] px-5 pt-4">
          <h2 className="text-[17px] font-semibold">{t("cleanup.tab.dev")}</h2>
          <p className="mt-0.5 text-xs text-text-secondary">
            {t("cleanup.dev.subtitle")}
          </p>
        </div>
        <div className="mx-auto flex max-w-[520px] flex-col items-center gap-3 px-6 py-14 text-center">
          <div className="flex size-11 items-center justify-center rounded-xl border border-border bg-card">
            <FolderOpen
              className="size-5 text-text-secondary"
              aria-hidden="true"
            />
          </div>
          <h3 className="text-base font-semibold">
            {t("cleanup.dev.first_title")}
          </h3>
          <p className="text-sm text-text-secondary">
            {t("cleanup.dev.first_desc")}
          </p>
          {settingsError && (
            <Notice tone="bad">
              {localizeBackendText(settingsError, locale)}
            </Notice>
          )}
          <div className="flex flex-wrap items-center justify-center gap-2">
            <Button
              kind="primary"
              busy={rootBusy}
              onClick={() => void addRootViaPicker()}
            >
              <FolderPlus className="size-3.5" />
              {t("cleanup.dev.add_root")}
            </Button>
            <Button kind="default" onClick={() => setManualOpen((v) => !v)}>
              {t("cleanup.dev.manual_path")}
            </Button>
          </div>
          {(manualOpen || pickerError) && (
            <div className="flex w-full flex-wrap items-center justify-center gap-2">
              <input
                value={manualPath}
                onChange={(e) => setManualPath(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter") void addRootManual();
                }}
                placeholder={t("cleanup.dev.path_placeholder")}
                aria-label={t("cleanup.settings.add_path")}
                className="h-8 min-w-[280px] flex-1 rounded-md border border-border-strong bg-card px-2 font-mono text-xs outline-none focus:border-accent"
              />
              <Button
                kind="primary"
                busy={rootBusy}
                disabled={!manualPath.trim()}
                onClick={() => void addRootManual()}
              >
                {t("cleanup.dev.path_confirm")}
              </Button>
            </div>
          )}
          {pickerError && (
            <div className="text-xs text-error">
              {t("cleanup.dev.picker_failed", { msg: pickerError })}
            </div>
          )}
        </div>
      </div>
    );
  }

  return (
    <div className="flex min-h-0 flex-1">
      <div className="flex min-w-0 flex-1 flex-col">
        <div
          ref={scrollRef}
          className="min-h-0 flex-1 overflow-y-auto px-5"
          onScroll={(event) => setDevScrollTop(event.currentTarget.scrollTop)}
        >
          <div className="mx-auto max-w-[1320px] pb-6 pt-4">
            <div className="flex flex-wrap items-start justify-between gap-3">
              <div className="min-w-0">
                <h2 className="text-[17px] font-semibold">
                  {t("cleanup.tab.dev")}
                </h2>
                <p className="mt-0.5 text-xs text-text-secondary">
                  {t("cleanup.dev.subtitle")}
                </p>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  kind="default"
                  busy={rootBusy}
                  disabled={scanning || rootBusy}
                  onClick={() => void addRootViaPicker()}
                >
                  <FolderPlus className="size-3.5" />
                  {t("cleanup.dev.add_root")}
                </Button>
                <Button
                  kind="default"
                  busy={scanning}
                  disabled={scanning || !!refreshing}
                  onClick={() => void startScan()}
                >
                  <RefreshCw className="size-3.5" />
                  {t("cleanup.refresh")}
                </Button>
              </div>
            </div>

            <div className="mt-3">
              <SnapshotNotice />
            </div>

            {scan && (
              <div className="mt-1.5 flex flex-col gap-0.5 text-[11px] text-text-muted">
                <span>
                  {t("cleanup.snapshot.full_scan_meta", {
                    time: formatDateTime(scan.createdAtMs, locale),
                    elapsed: formatElapsed(scan.durationMs ?? 0),
                  })}
                </span>
                {scan.refreshedAtMs && (
                  <span>
                    {t(
                      scan.refreshDurationMs != null
                        ? "cleanup.snapshot.refresh_meta"
                        : "cleanup.snapshot.refresh_meta_no_elapsed",
                      {
                        time: formatDateTime(scan.refreshedAtMs, locale),
                        scope: refreshScopeLabel(scan.refreshScope, locale),
                        elapsed:
                          scan.refreshDurationMs != null
                            ? formatElapsed(scan.refreshDurationMs)
                            : "",
                      }
                    )}
                  </span>
                )}
              </div>
            )}

            <div className="mt-3">
              <Segmented
                label={t("cleanup.tab.dev")}
                value={devTab}
                options={[
                  ["projects", t("cleanup.sub.projects")],
                  ["worktrees", t("cleanup.sub.worktrees")],
                  ["caches", t("cleanup.sub.caches")],
                ]}
                onChange={(value) =>
                  setDevTab(value as "projects" | "worktrees" | "caches")
                }
              />
            </div>

            {devTab === "caches" ? (
              <div className="mt-3">
                {scanning && scanningBar}
                {scanErrorNotice}
                <GlobalCachesPanel showSnapshotNotice={false} />
              </div>
            ) : devTab === "worktrees" ? (
              <div className="mt-3">
                {scanning && scanningBar}
                {scanErrorNotice}
                {incompleteNotice}
                <WorktreesPanel compact showSnapshotNotice={false} />
              </div>
            ) : (
              <>
                <div className="mt-3 flex flex-col gap-2">
                  {rootBar}
                  {settingsError && (
                    <Notice tone="bad">
                      {localizeBackendText(settingsError, locale)}
                    </Notice>
                  )}
                  {scanningBar}
                  {scanErrorNotice}
                  {status?.state === "cancelled" && (
                    <Notice tone="warn">{t("cleanup.scan_cancelled")}</Notice>
                  )}
                  {incompleteNotice}
                </div>

                <div className="mt-3">{summaryCards}</div>
                {viewingPartial && (
                  <div className="mt-1.5 text-[11px] text-text-muted">
                    {t("cleanup.scan_partial_note")}
                  </div>
                )}

                {!scan && !scanning && !scanLoading && (
                  <div className="mt-6 flex flex-col items-center gap-3 rounded-lg border border-border bg-card px-6 py-10 text-center">
                    <h3 className="text-sm font-semibold">
                      {t("cleanup.not_scanned")}
                    </h3>
                    <p className="text-xs text-text-secondary">
                      {t("cleanup.dev.subtitle")}
                    </p>
                    <Button kind="primary" onClick={() => void startScan()}>
                      <RefreshCw className="size-3.5" />
                      {t("cleanup.refresh")}
                    </Button>
                  </div>
                )}
                {scanLoading && <Loading />}

                {(scan || (scanning && partialScan)) && (
                  <>
                    <div className="mt-3 flex flex-wrap items-center gap-2">
                      <div className="relative min-w-[200px] flex-1">
                        <FolderOpen className="pointer-events-none absolute left-2.5 top-1/2 size-3.5 -translate-y-1/2 text-text-muted" />
                        <input
                          value={devFilters.query}
                          onChange={(e) =>
                            setDevFilters({ query: e.target.value })
                          }
                          placeholder={t("cleanup.dev.search_placeholder")}
                          aria-label={t("cleanup.dev.search_placeholder")}
                          className="h-8 w-full rounded-md border border-border-strong bg-card pl-8 pr-2 text-sm outline-none focus:border-accent"
                        />
                      </div>
                      <select
                        aria-label={t("cleanup.dev.filter.kind")}
                        value={devFilters.kind}
                        onChange={(e) =>
                          setDevFilters({ kind: e.target.value })
                        }
                        className="h-8 rounded-md border border-border-strong bg-card px-2 text-sm"
                      >
                        <option value="all">
                          {t("cleanup.dev.kindfilter.all")}
                        </option>
                        <option value="rust">Rust</option>
                        <option value="node">Node</option>
                        <option value="go">Go</option>
                        <option value="python">Python</option>
                        <option value="swift">Swift</option>
                        <option value="git">Git</option>
                      </select>
                      <select
                        aria-label={t("cleanup.dev.filter.status")}
                        value={devFilters.status}
                        onChange={(e) =>
                          setDevFilters({ status: e.target.value })
                        }
                        className="h-8 rounded-md border border-border-strong bg-card px-2 text-sm"
                      >
                        <option value="all">
                          {t("cleanup.dev.statusfilter.all")}
                        </option>
                        <option value="cleanable">
                          {t("cleanup.dev.statusfilter.cleanable")}
                        </option>
                        <option value="building">
                          {t("cleanup.dev.statusfilter.building")}
                        </option>
                        <option value="protected">
                          {t("cleanup.dev.statusfilter.protected")}
                        </option>
                        <option value="unknown">
                          {t("cleanup.dev.statusfilter.unknown")}
                        </option>
                        <option value="idle">
                          {t("cleanup.dev.statusfilter.idle")}
                        </option>
                      </select>
                      <select
                        aria-label={t("cleanup.dev.filter.sort_label")}
                        value={devFilters.sort}
                        onChange={(e) =>
                          setDevFilters({
                            sort: e.target.value as typeof devFilters.sort,
                          })
                        }
                        className="h-8 rounded-md border border-border-strong bg-card px-2 text-sm"
                      >
                        <option value="size">
                          {t("cleanup.dev.sort.size")}
                        </option>
                        <option value="build">
                          {t("cleanup.dev.sort.build")}
                        </option>
                        <option value="cleanable">
                          {t("cleanup.dev.sort.cleanable")}
                        </option>
                        <option value="name">
                          {t("cleanup.dev.sort.name")}
                        </option>
                        <option value="activity">
                          {t("cleanup.dev.sort.activity")}
                        </option>
                      </select>
                      <label className="flex cursor-pointer items-center gap-1.5 text-xs">
                        <input
                          type="checkbox"
                          checked={devFilters.onlyCleanable}
                          onChange={(e) =>
                            setDevFilters({ onlyCleanable: e.target.checked })
                          }
                        />
                        {t("cleanup.dev.only_cleanable")}
                      </label>
                      <label className="flex cursor-pointer items-center gap-1.5 text-xs">
                        <input
                          type="checkbox"
                          checked={devFilters.onlyProtected}
                          onChange={(e) =>
                            setDevFilters({ onlyProtected: e.target.checked })
                          }
                        />
                        {t("cleanup.dev.only_protected")}
                      </label>
                      <Button
                        kind="ghost"
                        onClick={() =>
                          setDevFilters({
                            query: "",
                            kind: "all",
                            status: "all",
                            sort: "size",
                            onlyCleanable: false,
                            onlyProtected: false,
                          })
                        }
                      >
                        {t("cleanup.dev.clear_filters")}
                      </Button>
                      <span className="text-xs text-text-muted">
                        {t("cleanup.dev.shown", {
                          shown: filtered.length,
                          eligible: eligibleCount,
                        })}
                      </span>
                    </div>

                    <div className="mt-3 overflow-x-auto rounded-lg border border-border bg-card">
                      <table className="w-full min-w-[760px] border-collapse text-sm">
                        <thead>
                          <tr className="border-b border-border bg-card-secondary text-xs text-text-secondary">
                            <th className="w-9 px-3 py-2 text-left">
                              <Checkbox
                                checked={allVisibleSelected}
                                indeterminate={
                                  visibleSelectedCount > 0 &&
                                  !allVisibleSelected
                                }
                                disabled={
                                  visibleSelectableIds.length === 0 ||
                                  !snapshotUsable
                                }
                                label={t("cleanup.dev.select_all_projects")}
                                title={
                                  snapshotUsable
                                    ? t("cleanup.dev.select_all_projects")
                                    : t("cleanup.snapshot.readonly_tip")
                                }
                                onChange={(next) =>
                                  setSelection(visibleSelectableIds, next)
                                }
                              />
                            </th>
                            <th className="px-2 py-2 text-left font-medium">
                              {t("cleanup.dev.col.project")}
                            </th>
                            <th className="px-2 py-2 text-left font-medium">
                              {t("cleanup.dev.col.kind")}
                            </th>
                            <th className="px-2 py-2 text-right font-medium">
                              {t("cleanup.dev.col.total")}
                            </th>
                            <th className="px-2 py-2 text-right font-medium">
                              {t("cleanup.dev.col.build")}
                            </th>
                            <th className="px-2 py-2 text-right font-medium">
                              {t("cleanup.dev.col.cleanable")}
                            </th>
                            <th className="px-2 py-2 text-left font-medium">
                              {t("cleanup.dev.col.activity")}
                            </th>
                            <th className="px-3 py-2 text-left font-medium">
                              {t("cleanup.dev.col.status")}
                            </th>
                          </tr>
                        </thead>
                        <tbody>
                          {paged.map((project) => {
                            const ids = candidateIdsForProject(project);
                            const eligible = ids.length > 0;
                            const checked =
                              eligible && ids.every((id) => selected.has(id));
                            const indeterminate =
                              eligible &&
                              ids.some((id) => selected.has(id)) &&
                              !checked;
                            const disabledReason = localizeBackendText(
                              project.protectedReasons[0] ??
                                project.statusReasons[0] ??
                                t("cleanup.dev.no_cleanable_note"),
                              locale
                            );
                            const activity = relativeTime(
                              project.activityMs,
                              locale
                            );
                            return (
                              <tr
                                key={project.id}
                                onClick={() => setInspector(project.id)}
                                className={cn(
                                  "cursor-pointer border-b border-border align-top last:border-b-0 hover:bg-hover/60",
                                  inspectorId === project.id && "bg-selected/60"
                                )}
                              >
                                <td className="px-3 py-2.5">
                                  <Checkbox
                                    checked={checked}
                                    indeterminate={indeterminate}
                                    disabled={!eligible || !snapshotUsable}
                                    label={t("cleanup.dev.select_project", {
                                      name: project.name,
                                    })}
                                    title={
                                      snapshotUsable
                                        ? eligible
                                          ? project.name
                                          : disabledReason
                                        : t("cleanup.snapshot.readonly_tip")
                                    }
                                    onChange={(next) => setSelection(ids, next)}
                                  />
                                </td>
                                <td className="max-w-[260px] px-2 py-2.5">
                                  <div className="flex items-center gap-1">
                                    <button
                                      type="button"
                                      className="max-w-[200px] truncate text-left font-medium hover:underline"
                                      title={project.name}
                                      onClick={(e) => {
                                        e.stopPropagation();
                                        setInspector(project.id);
                                      }}
                                    >
                                      {project.name}
                                    </button>
                                    <button
                                      type="button"
                                      aria-label={t(
                                        "cleanup.dev.refresh_project",
                                        { name: project.name }
                                      )}
                                      title={
                                        snapshotUsable && scan
                                          ? t("cleanup.dev.refresh_project", {
                                              name: project.name,
                                            })
                                          : t("cleanup.snapshot.readonly_tip")
                                      }
                                      disabled={
                                        !snapshotUsable ||
                                        !scan ||
                                        project.status === "analyzing"
                                      }
                                      onClick={(e) => {
                                        e.stopPropagation();
                                        void refreshProject(project.id);
                                      }}
                                      className="flex-none rounded p-0.5 text-text-muted hover:bg-hover hover:text-text-primary disabled:opacity-40"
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
                                  </div>
                                  <div
                                    className="max-w-[240px] truncate font-mono text-[11px] text-text-muted"
                                    title={project.path}
                                  >
                                    {project.path}
                                  </div>
                                </td>
                                <td className="px-2 py-2.5">
                                  <div className="flex flex-wrap gap-1">
                                    {project.kinds.map((kind) => (
                                      <Tag key={kind}>
                                        {projectKindLabel(kind, locale)}
                                      </Tag>
                                    ))}
                                    {project.isWorkspace && (
                                      <Tag>
                                        {t("cleanup.dev.tag.workspace")}
                                      </Tag>
                                    )}
                                    {project.rust?.customDir && (
                                      <Tag>{t("cleanup.dev.tag.custom")}</Tag>
                                    )}
                                    {project.status === "protected" && (
                                      <Tag tone="wait">
                                        {t("cleanup.dev.tag.protected")}
                                      </Tag>
                                    )}
                                  </div>
                                </td>
                                <td className="whitespace-nowrap px-2 py-2.5 text-right tabular-nums">
                                  {formatBytes(project.totalBytes)}
                                </td>
                                <td className="whitespace-nowrap px-2 py-2.5 text-right tabular-nums">
                                  {formatBytes(project.buildBytes)}
                                </td>
                                <td className="whitespace-nowrap px-2 py-2.5 text-right tabular-nums">
                                  {project.cleanableCount > 0 ? (
                                    <span className="font-medium">
                                      {formatBytes(project.cleanableBytes)}
                                      {project.status === "building" && (
                                        <span className="ml-1.5 text-[11px] font-normal text-warning">
                                          {t("cleanup.dev.status.building")}
                                        </span>
                                      )}
                                    </span>
                                  ) : (
                                    <span className="text-text-muted">0 B</span>
                                  )}
                                </td>
                                <td
                                  className="whitespace-nowrap px-2 py-2.5 text-xs"
                                  title={t("cleanup.dev.activity_evidence")}
                                >
                                  {activity ?? t("cleanup.unknown")}
                                </td>
                                <td className="whitespace-nowrap px-3 py-2.5">
                                  <span
                                    title={[
                                      ...project.protectedReasons,
                                      ...project.statusReasons,
                                    ]
                                      .map((reason) =>
                                        localizeBackendText(reason, locale)
                                      )
                                      .join("；")}
                                  >
                                    <Tag
                                      tone={projectStatusTone(project.status)}
                                    >
                                      {t(
                                        `cleanup.dev.status.${project.status}`
                                      )}
                                    </Tag>
                                  </span>
                                </td>
                              </tr>
                            );
                          })}
                          {paged.length === 0 && (
                            <tr>
                              <td
                                colSpan={8}
                                className="px-3 py-10 text-center"
                              >
                                <div className="text-sm font-medium">
                                  {t("cleanup.dev.empty")}
                                </div>
                                <div className="mt-1 text-xs text-text-secondary">
                                  {t("cleanup.dev.empty_hint")}
                                </div>
                              </td>
                            </tr>
                          )}
                        </tbody>
                      </table>
                    </div>

                    {filtered.length > PAGE_SIZE && (
                      <div className="mt-2 flex items-center justify-end gap-2 text-xs text-text-secondary">
                        <span>
                          {t("cleanup.dev.filters.count", {
                            from: safePage * PAGE_SIZE + 1,
                            to: Math.min(
                              filtered.length,
                              (safePage + 1) * PAGE_SIZE
                            ),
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
                          onClick={() =>
                            setPage((p) => Math.min(maxPage, p + 1))
                          }
                        >
                          {t("cleanup.dev.next")}
                        </Button>
                      </div>
                    )}
                  </>
                )}
              </>
            )}
          </div>
        </div>

        {devTab === "projects" && scan && !scanning && (
          <div className="flex-none border-t border-border bg-bg px-5 py-2.5">
            <div className="mx-auto flex max-w-[1320px] flex-wrap items-center gap-x-3 gap-y-2">
              <div className="min-w-0 flex-1">
                {effectiveSelectedIds.length > 0 ? (
                  <div className="text-sm text-text-secondary">
                    {t("cleanup.dev.selected_summary", {
                      projects: selectedProjects.length,
                      objects: effectiveSelectedIds.length,
                      bytes: formatBytes(selectedBytes),
                    })}
                    {unavailableCount > 0 && (
                      <span className="ml-2 text-text-muted">
                        {t("cleanup.dev.skipped_summary", {
                          n: unavailableCount,
                        })}
                      </span>
                    )}
                  </div>
                ) : (
                  <div className="text-xs text-text-muted">
                    {t("cleanup.dev.no_selection")}
                  </div>
                )}
                {hiddenSelection.projects > 0 && (
                  <div className="mt-0.5 flex items-center gap-2 text-xs text-warning">
                    <span>
                      {t("cleanup.dev.hidden_selected", {
                        n: hiddenSelection.projects,
                      })}
                    </span>
                    <button
                      type="button"
                      className="underline"
                      onClick={() => setSelection(hiddenSelection.ids, false)}
                    >
                      {t("cleanup.dev.cancel_hidden")}
                    </button>
                  </div>
                )}
                {planError && !planDialogOpen && (
                  <div className="mt-0.5 text-xs text-error" role="alert">
                    {t(`cleanup.error.${planError.code}`, planError.message)}
                  </div>
                )}
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <Button
                  kind="default"
                  busy={protectBusy}
                  disabled={selectedProjects.length === 0 || !snapshotUsable}
                  onClick={() => void protectSelected()}
                >
                  <Shield className="size-3.5" />
                  {t("cleanup.dev.bulk_protect")}
                </Button>
                <Button
                  kind="default"
                  disabled={effectiveSelectedIds.length === 0}
                  onClick={() => setSelection(effectiveSelectedIds, false)}
                >
                  {t("cleanup.dev.clear_selection")}
                </Button>
                <Button
                  kind="primary"
                  busy={planBusy}
                  disabled={
                    effectiveSelectedIds.length === 0 || !snapshotUsable
                  }
                  onClick={() => void createPlan(effectiveSelectedIds)}
                >
                  {t("cleanup.dev.view_plan")}
                </Button>
              </div>
            </div>
          </div>
        )}
      </div>

      {devTab === "projects" && inspectorProject && (
        <Inspector
          title={inspectorProject.name}
          subtitle={inspectorProject.path}
          onClose={() => setInspector(null)}
        >
          <InspectorSection title={t("cleanup.dev.inspector.title")}>
            <dl className="grid grid-cols-[110px_minmax(0,1fr)] gap-x-3 gap-y-1.5 text-xs">
              <dt className="text-text-secondary">
                {t("cleanup.dev.inspector.path")}
              </dt>
              <dd className="break-all font-mono">{inspectorProject.path}</dd>
              <dt className="text-text-secondary">
                {t("cleanup.dev.col.kind")}
              </dt>
              <dd>
                {inspectorProject.kinds
                  .map((kind) => projectKindLabel(kind, locale))
                  .join(" · ")}
              </dd>
              {inspectorProject.repo && (
                <>
                  <dt className="text-text-secondary">
                    {t("cleanup.dev.inspector.repo")}
                  </dt>
                  <dd>{inspectorProject.repo}</dd>
                </>
              )}
              {inspectorProject.branch && (
                <>
                  <dt className="text-text-secondary">
                    {t("cleanup.dev.inspector.branch")}
                  </dt>
                  <dd className="font-mono">{inspectorProject.branch}</dd>
                </>
              )}
              {inspectorProject.isGit && (
                <>
                  <dt className="text-text-secondary">
                    {t("cleanup.dev.inspector.worktree")}
                  </dt>
                  <dd>
                    {inspectorProject.isWorktree
                      ? inspectorProject.mainWorktree
                        ? t("cleanup.dev.inspector.main_worktree")
                        : t("cleanup.dev.inspector.linked_worktree")
                      : "—"}
                  </dd>
                </>
              )}
              <dt className="text-text-secondary">
                {t("cleanup.dev.col.status")}
              </dt>
              <dd>
                <Tag tone={projectStatusTone(inspectorProject.status)}>
                  {t(`cleanup.dev.status.${inspectorProject.status}`)}
                </Tag>
              </dd>
              <dt className="text-text-secondary">
                {t("cleanup.dev.col.activity")}
              </dt>
              <dd>
                {relativeTime(inspectorProject.activityMs, locale) ??
                  t("cleanup.unknown")}
                <span className="block text-text-muted">
                  {t("cleanup.dev.activity_evidence")}
                </span>
              </dd>
            </dl>
          </InspectorSection>
          <InspectorSection title={t("cleanup.dev.inspector.components")}>
            <dl className="grid grid-cols-[110px_minmax(0,1fr)] gap-x-3 gap-y-1.5 text-xs">
              <dt className="text-text-secondary">
                {t("cleanup.dev.inspector.source")}
              </dt>
              <dd className="tabular-nums">
                {formatBytes(inspectorProject.sourceBytes)}
              </dd>
              <dt className="text-text-secondary">
                {t("cleanup.dev.inspector.build")}
              </dt>
              <dd className="tabular-nums">
                {formatBytes(inspectorProject.buildBytes)}
              </dd>
              <dt className="text-text-secondary">
                {t("cleanup.dev.inspector.deps")}
              </dt>
              <dd className="tabular-nums">
                {formatBytes(inspectorProject.depsBytes)}
              </dd>
              <dt className="text-text-secondary">
                {t("cleanup.dev.inspector.other")}
              </dt>
              <dd className="tabular-nums">
                {formatBytes(inspectorProject.otherBytes)}
              </dd>
              <dt className="text-text-secondary font-medium">
                {t("cleanup.dev.col.total")}
              </dt>
              <dd className="font-medium tabular-nums">
                {formatBytes(inspectorProject.totalBytes)}
              </dd>
              <dt className="text-text-secondary">
                {t("cleanup.dev.inspector.cleanable")}
              </dt>
              <dd className="tabular-nums">
                {formatBytes(inspectorProject.cleanableBytes)}
              </dd>
              <dt className="text-text-secondary">
                {t("cleanup.dev.inspector.protected")}
              </dt>
              <dd className="tabular-nums">
                {formatBytes(inspectorProject.protectedBytes)}
              </dd>
            </dl>
          </InspectorSection>
          {(inspectorProject.protectedReasons.length > 0 ||
            inspectorProject.statusReasons.length > 0) && (
            <InspectorSection title={t("cleanup.dev.inspector.reasons")}>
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
          )}
          {inspectorAssets.length > 0 && (
            <InspectorSection title={t("cleanup.dev.inspector.assets")}>
              <div className="space-y-2">
                {inspectorAssets.map((asset) => {
                  const selectedHere = selected.has(asset.id);
                  const tone =
                    asset.risk === "high"
                      ? "bad"
                      : asset.risk === "medium"
                        ? "wait"
                        : "live";
                  return (
                    <div
                      key={asset.id}
                      className="rounded-md border border-border bg-card-secondary p-2.5"
                    >
                      <div className="flex items-start gap-2">
                        <Checkbox
                          checked={selectedHere}
                          disabled={!asset.cleanable || !snapshotUsable}
                          label={asset.displayName}
                          title={
                            !snapshotUsable
                              ? t("cleanup.snapshot.readonly_tip")
                              : asset.cleanable
                                ? asset.displayName
                                : localizeBackendText(
                                    asset.reasons[0] ??
                                      t("cleanup.cache.readonly"),
                                    locale
                                  )
                          }
                          onChange={(next) => {
                            if (snapshotUsable) {
                              setSelection([asset.id], next);
                            }
                          }}
                        />
                        <div className="min-w-0 flex-1">
                          <div className="flex flex-wrap items-center gap-1.5">
                            <span className="text-xs font-medium">
                              {asset.displayName}
                            </span>
                            <Tag tone={tone}>
                              {t(`cleanup.asset.risk.${asset.risk}`)}
                            </Tag>
                            {asset.requiresReinstall && (
                              <Tag tone="wait">
                                {t("cleanup.asset.reinstall")}
                              </Tag>
                            )}
                            {asset.requiresRebuild &&
                              !asset.requiresReinstall && (
                                <Tag>{t("cleanup.asset.rebuild")}</Tag>
                              )}
                          </div>
                          <div className="mt-0.5 break-all font-mono text-[11px] text-text-muted">
                            {asset.path}
                          </div>
                          <div className="mt-1 flex flex-wrap gap-x-2 text-[11px] text-text-secondary">
                            <span>
                              {formatAssetKindLabel(asset.kind, locale)}
                            </span>
                            <span>
                              {formatBytes(asset.allocatedBytes)} ·{" "}
                              {t("cleanup.dev.inspector.cleanable")}{" "}
                              {formatBytes(asset.reclaimableBytes)}
                            </span>
                          </div>
                          {(asset.reasons.length > 0 || !asset.cleanable) && (
                            <div className="mt-1 text-[11px] text-warning">
                              {asset.reasons
                                .map((r) => localizeBackendText(r, locale))
                                .join("；")}
                            </div>
                          )}
                          <div className="mt-1 text-[11px] text-text-muted">
                            {localizeBackendText(asset.recovery, locale)}
                          </div>
                        </div>
                      </div>
                    </div>
                  );
                })}
              </div>
            </InspectorSection>
          )}
          <InspectorSection title={t("cleanup.dev.inspector.impact")}>
            <p className="text-xs text-text-secondary">
              {t("cleanup.dev.inspector.impact_text")}
            </p>
          </InspectorSection>
          <div className="flex flex-col gap-2 px-5 pb-5">
            {inspectorProject.rust && (
              <Button
                kind="primary"
                onClick={() => {
                  navigate(
                    `/cleanup/dev/rust?project=${encodeURIComponent(inspectorProject.id)}`
                  );
                }}
              >
                {t("cleanup.dev.inspector.open_rust")}
              </Button>
            )}
            <Button
              kind="default"
              onClick={() => {
                void cleanupApi
                  .revealInFinder(inspectorProject.path)
                  .catch((error) => {
                    toast("error", cleanupErrorText(error));
                  });
              }}
            >
              <FolderOpen className="size-3.5" />
              {t("cleanup.dev.inspector.reveal")}
            </Button>
          </div>
        </Inspector>
      )}
    </div>
  );
}
