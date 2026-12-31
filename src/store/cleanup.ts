import { create } from "zustand";
import {
  cleanupApi,
  cleanupErrorCode,
  cleanupErrorText,
} from "@/lib/cleanupApi";
import {
  candidateIdsForProject,
  findProjectById,
  worktreeRemovableState,
} from "@/types/cleanup";
import type {
  AssetView,
  CleanupSettingsInput,
  CleanupSettingsView,
  ExecutionResultView,
  HistoryDetail,
  HistorySummary,
  PlanView,
  Project,
  ProtectionsView,
  ScanPartialView,
  ScanSnapshot,
  ScanStatusView,
} from "@/types/cleanup";

export interface DevFilters {
  query: string;
  kind: string;
  status: string;
  sort: "size" | "build" | "cleanable" | "name" | "activity";
  onlyCleanable: boolean;
  onlyProtected: boolean;
}

export interface ApiErrorInfo {
  code: string;
  message: string;
}

export interface AddProtectionEntry {
  kind: string;
  value: string;
  note?: string;
}

export interface AddProtectionsResult {
  added: number;
  duplicates: number;
  failed: ApiErrorInfo | null;
}

interface CleanupState {
  settings: CleanupSettingsView | null;
  protections: ProtectionsView | null;
  settingsError: string | null;

  status: ScanStatusView | null;
  scan: ScanSnapshot | null;
  partialScan: ScanPartialView | null;
  scanError: string | null;
  scanLoading: boolean;
  refreshing: string | null;

  selected: Set<string>;

  plan: PlanView | null;
  planDialogOpen: boolean;
  planBusy: boolean;
  planError: ApiErrorInfo | null;
  executing: boolean;
  executionLost: boolean;
  planPollFailures: number;
  progress: {
    doneItems: number;
    totalItems: number;
    completedItems: number;
    skippedItems: number;
    failedItems: number;
    freedBytes: number;
    currentProject: string | null;
    currentPath: string | null;
  } | null;
  result: ExecutionResultView | null;

  history: HistorySummary[];
  historyError: string | null;
  historyLoading: boolean;
  historyDetail: HistoryDetail | null;
  historyDetailId: string | null;
  historyDetailLoading: boolean;

  devFilters: DevFilters;
  devTab: "projects" | "worktrees" | "caches";
  worktreeMode: "clean" | "remove" | "prune";
  inspectorProjectId: string | null;
  inspectorWorktreeId: string | null;
  worktreeQuery: string;
  worktreeStatus: string;
  worktreeSort: "size" | "name";
  expandedRepos: Record<string, boolean>;
  devScrollTop: number;

  init(): Promise<void>;
  loadSettings(): Promise<void>;
  refreshStatus(): Promise<void>;
  startScan(): Promise<void>;
  cancelScan(): Promise<void>;
  handleScanProgress(payload: {
    scan_id: string;
    generation: number;
    phase: string;
    entries_scanned: number;
    projects_found: number;
    candidates_found: number;
    permission_denied: number;
    errors_total: number;
    elapsed_ms: number;
  }): void;
  handleScanFinished(payload: {
    scan_id: string;
    generation: number;
    state: string;
    projects: number;
    candidates: number;
    incomplete: boolean;
    permission_denied: number;
    errors_total: number;
    elapsed_ms: number;
    error_message: string | null;
  }): Promise<void>;
  loadScanResult(): Promise<void>;
  refreshProject(projectId: string): Promise<void>;
  refreshRepo(repoRoot: string): Promise<void>;
  refreshRoot(root: string): Promise<void>;
  refreshGlobal(): Promise<void>;
  clearScanError(): void;

  toggleCandidate(id: string): void;
  setSelection(ids: string[], selected: boolean): void;
  clearSelection(): void;

  createPlan(ids?: string[]): Promise<boolean>;
  confirmPlan(): Promise<void>;
  handlePlanProgress(payload: {
    plan_id: string;
    done_items: number;
    total_items: number;
    completed_items: number;
    skipped_items: number;
    failed_items: number;
    freed_bytes: number;
    current_project: string | null;
    current_path: string | null;
  }): void;
  pollPlanResult(planId: string): Promise<ExecutionResultView | null>;
  cancelPlanExecution(): Promise<void>;
  closePlan(): void;
  dismissPlanError(): void;

  loadHistory(): Promise<void>;
  loadHistoryDetail(id: string | null): Promise<void>;
  refreshAfterMutation(): Promise<void>;

  saveDevRoots(roots: string[]): Promise<boolean>;
  saveSettings(input: CleanupSettingsInput): Promise<boolean>;
  addProtection(kind: string, value: string, note?: string): Promise<boolean>;
  addProtectionsBatch(
    entries: AddProtectionEntry[]
  ): Promise<AddProtectionsResult>;
  removeProtection(id: string): Promise<void>;
  setDevFilters(patch: Partial<DevFilters>): void;
  setDevTab(tab: "projects" | "worktrees" | "caches"): void;
  setWorktreeMode(mode: "clean" | "remove" | "prune"): void;
  setInspectorProject(id: string | null): void;
  setInspectorWorktree(id: string | null): void;
  setWorktreeQuery(query: string): void;
  setWorktreeStatus(status: string): void;
  setWorktreeSort(sort: "size" | "name"): void;
  toggleRepoExpanded(repoKey: string, open?: boolean): void;
  setDevScrollTop(top: number): void;
}

const DEFAULT_FILTERS: DevFilters = {
  query: "",
  kind: "all",
  status: "all",
  sort: "size",
  onlyCleanable: false,
  onlyProtected: false,
};

// Monotonic guard for scan-result loads: a response that belongs to an older
// scan/root configuration must never overwrite the current snapshot.
let scanLoadSeq = 0;
let partialTimer: ReturnType<typeof setTimeout> | null = null;
let partialPollToken = 0;
let partialPollingActive = false;

function stopPartialPolling() {
  partialPollToken += 1;
  partialPollingActive = false;
  if (partialTimer !== null) {
    clearTimeout(partialTimer);
    partialTimer = null;
  }
}

function partialFingerprint(partial: ScanPartialView | null): string {
  if (!partial) return "";
  return [
    partial.scanId,
    partial.generation,
    partial.phase,
    partial.projects
      .map(
        (p) =>
          `${p.id}:${p.status}:${p.totalBytes}:${p.buildBytes}:${p.cleanableBytes}:${p.cleanableCount}:${p.rust?.profiles.length ?? 0}:${p.assets?.length ?? 0}`
      )
      .join(","),
  ].join("|");
}

function normalizeProject(project: Project, assets: AssetView[]): Project {
  return {
    ...project,
    assets,
    rust: project.rust
      ? {
          ...project.rust,
          profileCleanableBytes: project.rust.profileCleanableBytes ?? 0,
          profileCleanableCount: project.rust.profileCleanableCount ?? 0,
          standardCleanableBytes: project.rust.standardCleanableBytes ?? 0,
          standardCleanableCount: project.rust.standardCleanableCount ?? 0,
          profiles: project.rust.profiles.map((profile) => ({
            ...profile,
            rows: profile.rows.map((row) => ({
              ...row,
              cleanupMode: row.cleanupMode ?? "",
              requiresRebuild: row.requiresRebuild ?? false,
            })),
          })),
        }
      : null,
  };
}

function normalizePartial(
  partial: ScanPartialView,
  previous: ScanSnapshot | null
): ScanPartialView {
  const assetsByProject = new Map<string, AssetView[]>();
  for (const asset of previous?.assets ?? []) {
    if (!asset.projectId) continue;
    const list = assetsByProject.get(asset.projectId) ?? [];
    list.push(asset);
    assetsByProject.set(asset.projectId, list);
  }
  return {
    ...partial,
    projects: partial.projects.map((project) =>
      normalizeProject(
        project,
        project.assets && project.assets.length > 0
          ? project.assets
          : (assetsByProject.get(project.id) ?? [])
      )
    ),
  };
}

function startPartialPolling(
  get: () => CleanupState,
  set: (patch: Partial<CleanupState>) => void
) {
  if (partialPollingActive) return;
  partialPollingActive = true;
  const token = ++partialPollToken;
  const schedule = () => {
    if (token !== partialPollToken) return;
    // Serial polling: the next poll is scheduled only after the previous
    // request settles, so slow calls never pile up.
    partialTimer = setTimeout(() => {
      partialTimer = null;
      void (async () => {
        if (token !== partialPollToken) return;
        const status = get().status;
        if (!status || status.state !== "running") {
          if (token === partialPollToken) stopPartialPolling();
          return;
        }
        try {
          const partial = await cleanupApi.scanPartial();
          if (token !== partialPollToken) return;
          const latest = get().status;
          if (
            latest &&
            latest.state === "running" &&
            partial.generation === latest.generation
          ) {
            const normalized = normalizePartial(partial, get().scan);
            if (
              partialFingerprint(normalized) !==
              partialFingerprint(get().partialScan)
            ) {
              set({ partialScan: normalized });
            }
          }
        } catch {
          // NOT_FOUND between polls is expected when a scan finishes.
        }
        if (token === partialPollToken) schedule();
      })();
    }, 400);
  };
  schedule();
}

function normalizeSnapshot(scan: ScanSnapshot): ScanSnapshot {
  const assets = scan.assets ?? [];
  const assetsByProject = new Map<string, AssetView[]>();
  for (const asset of assets) {
    if (!asset.projectId) continue;
    const list = assetsByProject.get(asset.projectId) ?? [];
    list.push(asset);
    assetsByProject.set(asset.projectId, list);
  }
  return {
    ...scan,
    historical: scan.historical ?? false,
    stale: scan.stale ?? false,
    refreshedAtMs: scan.refreshedAtMs ?? null,
    refreshScope: scan.refreshScope ?? null,
    assets,
    globalCaches: scan.globalCaches ?? [],
    worktrees: (scan.worktrees ?? []).map((w) => ({
      ...w,
      repositoryId: w.repositoryId ?? "",
      commonGitDir: w.commonGitDir ?? "",
      gitDir: w.gitDir ?? "",
      branchFull: w.branchFull ?? null,
      activeState: w.activeState ?? "unknown",
      ignoredUnknownCount: w.ignoredUnknownCount ?? 0,
      ignoredProtected: (w.ignoredProtected ?? []).map((e) => ({
        ...e,
        class: e.class ?? (e.protected ? "protected" : "unknown"),
      })),
    })),
    projects: scan.projects.map((project) =>
      normalizeProject(project, assetsByProject.get(project.id) ?? [])
    ),
  };
}

const DUPLICATE_PROTECTION_CODES = new Set([
  "ALREADY_EXISTS",
  "PROTECTION_EXISTS",
  "PROTECTION_DUPLICATE",
  "DUPLICATE_PROTECTION",
  "PROTECTION_ALREADY_EXISTS",
  "PROTECTION_DUPLICATED",
  "PROTECTION_CONFLICT",
  "DUPLICATE",
]);

function scopedSelectedIds(state: {
  scan: ScanSnapshot | null;
  selected: Set<string>;
  devTab: "projects" | "worktrees" | "caches";
  worktreeMode: "clean" | "remove" | "prune";
}): string[] {
  const { scan, selected, devTab, worktreeMode } = state;
  if (!scan) return [];
  if (devTab === "caches") {
    return scan.globalCaches
      .filter(
        (cache) =>
          cache.cleanable &&
          cache.candidateId !== null &&
          selected.has(cache.candidateId)
      )
      .map((cache) => cache.candidateId as string);
  }
  if (devTab === "worktrees") {
    if (worktreeMode === "clean") {
      const ids = new Set<string>();
      for (const w of scan.worktrees) {
        for (const id of candidateIdsForProject(
          findProjectById(scan, w.projectId)
        )) {
          if (selected.has(id)) ids.add(id);
        }
      }
      return Array.from(ids);
    }
    const ids: string[] = [];
    for (const w of scan.worktrees) {
      const stateName = worktreeRemovableState(w);
      if (worktreeMode === "remove") {
        const id = `wt:${w.id}`;
        if (stateName === "removable" && selected.has(id)) ids.push(id);
      } else {
        const id = `wtp:${w.id}`;
        if (stateName === "prunable" && selected.has(id)) ids.push(id);
      }
    }
    return ids;
  }
  const ids = new Set<string>();
  for (const project of scan.projects) {
    for (const id of candidateIdsForProject(project)) {
      if (selected.has(id)) ids.add(id);
    }
  }
  return Array.from(ids);
}

export const useCleanup = create<CleanupState>((set, get) => ({
  settings: null,
  protections: null,
  settingsError: null,

  status: null,
  scan: null,
  partialScan: null,
  scanError: null,
  scanLoading: false,
  refreshing: null,

  selected: new Set<string>(),

  plan: null,
  planDialogOpen: false,
  planBusy: false,
  planError: null,
  executing: false,
  executionLost: false,
  planPollFailures: 0,
  progress: null,
  result: null,

  history: [],
  historyError: null,
  historyLoading: false,
  historyDetail: null,
  historyDetailId: null,
  historyDetailLoading: false,

  devFilters: DEFAULT_FILTERS,
  devTab: "projects",
  worktreeMode: "clean",
  inspectorProjectId: null,
  inspectorWorktreeId: null,
  worktreeQuery: "",
  worktreeStatus: "all",
  worktreeSort: "size",
  expandedRepos: {},
  devScrollTop: 0,

  async init() {
    await Promise.all([get().loadSettings(), get().refreshStatus()]);
    const status = get().status;
    if (status && status.state === "running") {
      startPartialPolling(get, set);
    }
    if (status && status.state === "completed" && !get().scan) {
      await get().loadScanResult();
    }
  },

  async loadSettings() {
    try {
      const [settings, protections] = await Promise.all([
        cleanupApi.settingsGet(),
        cleanupApi.protectionsList(),
      ]);
      set({ settings, protections, settingsError: null });
    } catch (error) {
      set({ settingsError: cleanupErrorText(error) });
    }
  },

  async refreshStatus() {
    try {
      const status = await cleanupApi.scanStatus();
      set({ status });
    } catch (error) {
      set({ scanError: cleanupErrorText(error) });
    }
  },

  async startScan() {
    if (get().status?.state === "running" || get().refreshing) return;
    scanLoadSeq += 1;
    stopPartialPolling();
    const currentScan = get().scan;
    set({
      scanError: null,
      planError: null,
      partialScan: null,
      scanLoading: false,
      selected: new Set<string>(),
      ...(currentScan ? { scan: { ...currentScan, stale: true } } : {}),
    });
    try {
      await cleanupApi.scanStart();
      await get().refreshStatus();
      startPartialPolling(get, set);
    } catch (error) {
      set({
        scanError: cleanupErrorText(error),
      });
    }
  },

  async cancelScan() {
    try {
      await cleanupApi.scanCancel(get().status?.scanId ?? null);
    } catch (error) {
      set({ scanError: cleanupErrorText(error) });
    }
  },

  handleScanProgress(payload) {
    const current = get().status;
    if (current && payload.generation < current.generation) return;
    startPartialPolling(get, set);
    set({
      status: {
        scanId: payload.scan_id,
        generation: payload.generation,
        state: "running",
        phase: payload.phase,
        entriesScanned: payload.entries_scanned,
        projectsFound: payload.projects_found,
        candidatesFound: payload.candidates_found,
        permissionDenied: payload.permission_denied,
        errorsTotal: payload.errors_total,
        startedAtMs: current?.startedAtMs ?? Date.now(),
        finishedAtMs: null,
        elapsedMs: payload.elapsed_ms,
        incomplete: false,
        errorMessage: null,
      },
    });
  },

  async handleScanFinished(payload) {
    const current = get().status;
    const state = payload.state as ScanStatusView["state"];
    if (current && payload.generation < current.generation) return;
    set({
      status: {
        scanId: payload.scan_id,
        generation: payload.generation,
        state,
        phase:
          state === "completed"
            ? "done"
            : state === "cancelled"
              ? "cancelled"
              : "failed",
        entriesScanned: current?.entriesScanned ?? 0,
        projectsFound: payload.projects,
        candidatesFound: payload.candidates,
        permissionDenied: payload.permission_denied,
        errorsTotal: payload.errors_total,
        startedAtMs: current?.startedAtMs ?? Date.now(),
        finishedAtMs: Date.now(),
        elapsedMs: payload.elapsed_ms,
        incomplete: payload.incomplete,
        errorMessage: payload.error_message,
      },
      scanError: payload.error_message,
    });
    stopPartialPolling();
    if (state === "completed") {
      set({ partialScan: null });
      await get().loadScanResult();
    } else {
      const scan = get().scan;
      set({
        partialScan: null,
        selected: new Set<string>(),
        ...(scan ? { scan: { ...scan, stale: true } } : {}),
      });
    }
    // keep `settings.lastScanAtMs` fresh in Settings view
    void get().loadSettings();
  },

  async loadScanResult() {
    const seq = ++scanLoadSeq;
    const expectedScanId = get().status?.scanId ?? null;
    set({ scanLoading: true });
    try {
      const scan = await cleanupApi.scanResult();
      if (seq !== scanLoadSeq) {
        set({ scanLoading: false });
        return;
      }
      const status = get().status;
      if (!status || (expectedScanId && status.scanId !== expectedScanId)) {
        set({ scanLoading: false });
        return;
      }
      const normalizedScan = normalizeSnapshot(scan);
      const previous = get().scan;
      const changed = !previous || previous.scanId !== normalizedScan.scanId;
      const readonly =
        normalizedScan.historical === true || normalizedScan.stale === true;
      set({
        scan: normalizedScan,
        scanLoading: false,
        selected: changed || readonly ? new Set<string>() : get().selected,
        inspectorProjectId:
          changed &&
          get().inspectorProjectId &&
          !findProjectById(normalizedScan, get().inspectorProjectId)
            ? null
            : get().inspectorProjectId,
      });
    } catch (error) {
      if (seq !== scanLoadSeq) {
        set({ scanLoading: false });
        return;
      }
      set({ scanLoading: false, scanError: cleanupErrorText(error) });
    } finally {
      if (seq === scanLoadSeq && get().scanLoading) {
        set({ scanLoading: false });
      }
    }
  },

  async refreshProject(projectId) {
    if (get().status?.state === "running" || get().refreshing) return;
    set({ refreshing: "project", scanError: null });
    try {
      const raw = await cleanupApi.refreshProject(projectId);
      const scan = normalizeSnapshot(raw);
      scanLoadSeq += 1;
      set({
        scan,
        scanLoading: false,
        selected: new Set<string>(),
        partialScan: null,
        plan: null,
        planDialogOpen: false,
        planError: null,
        executionLost: false,
        planPollFailures: 0,
        result: null,
        progress: null,
        executing: false,
      });
      await get().refreshStatus();
    } catch (error) {
      set({ scanError: cleanupErrorText(error) });
    } finally {
      set({ refreshing: null });
    }
  },

  async refreshRepo(repoRoot) {
    if (get().status?.state === "running" || get().refreshing) return;
    set({ refreshing: "repo", scanError: null });
    try {
      const raw = await cleanupApi.refreshRepo(repoRoot);
      const scan = normalizeSnapshot(raw);
      scanLoadSeq += 1;
      set({
        scan,
        scanLoading: false,
        selected: new Set<string>(),
        partialScan: null,
        plan: null,
        planDialogOpen: false,
        planError: null,
        executionLost: false,
        planPollFailures: 0,
        result: null,
        progress: null,
        executing: false,
      });
      await get().refreshStatus();
    } catch (error) {
      set({ scanError: cleanupErrorText(error) });
    } finally {
      set({ refreshing: null });
    }
  },

  async refreshRoot(root) {
    if (get().status?.state === "running" || get().refreshing) return;
    set({ refreshing: "root", scanError: null });
    try {
      const raw = await cleanupApi.refreshRoot(root);
      const scan = normalizeSnapshot(raw);
      scanLoadSeq += 1;
      set({
        scan,
        scanLoading: false,
        selected: new Set<string>(),
        partialScan: null,
        plan: null,
        planDialogOpen: false,
        planError: null,
        executionLost: false,
        planPollFailures: 0,
        result: null,
        progress: null,
        executing: false,
      });
      await get().refreshStatus();
    } catch (error) {
      set({ scanError: cleanupErrorText(error) });
    } finally {
      set({ refreshing: null });
    }
  },

  async refreshGlobal() {
    if (get().status?.state === "running" || get().refreshing) return;
    set({ refreshing: "global", scanError: null });
    try {
      const raw = await cleanupApi.refreshGlobal();
      const scan = normalizeSnapshot(raw);
      scanLoadSeq += 1;
      set({
        scan,
        scanLoading: false,
        selected: new Set<string>(),
        partialScan: null,
        plan: null,
        planDialogOpen: false,
        planError: null,
        executionLost: false,
        planPollFailures: 0,
        result: null,
        progress: null,
        executing: false,
      });
      await get().refreshStatus();
    } catch (error) {
      set({ scanError: cleanupErrorText(error) });
    } finally {
      set({ refreshing: null });
    }
  },

  clearScanError() {
    set({ scanError: null });
  },

  toggleCandidate(id) {
    const next = new Set(get().selected);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    set({ selected: next, planError: null });
  },

  setSelection(ids, selected) {
    const next = new Set(get().selected);
    for (const id of ids) {
      if (selected) next.add(id);
      else next.delete(id);
    }
    set({ selected: next, planError: null });
  },

  clearSelection() {
    set({ selected: new Set<string>() });
  },

  async createPlan(ids) {
    const state = get();
    const selected = ids
      ? Array.from(new Set(ids)).filter((id) => state.selected.has(id))
      : scopedSelectedIds(state);
    if (selected.length === 0) {
      set({
        planBusy: false,
        planError: { code: "EMPTY_SELECTION", message: "" },
      });
      return false;
    }
    set({ planBusy: true, planError: null });
    try {
      const plan = await cleanupApi.planCreate(selected);
      set({
        plan,
        planDialogOpen: true,
        planBusy: false,
        planError: null,
        progress: null,
        result: null,
        executing: false,
        executionLost: false,
        planPollFailures: 0,
      });
      return true;
    } catch (error) {
      set({
        planBusy: false,
        planError: {
          code: cleanupErrorCode(error),
          message: cleanupErrorText(error),
        },
      });
      return false;
    }
  },

  async confirmPlan() {
    const state = get();
    const plan = state.plan;
    if (
      !plan ||
      state.planBusy ||
      state.executing ||
      state.result ||
      state.executionLost
    )
      return;
    set({ planBusy: true, planError: null, planPollFailures: 0 });
    try {
      await cleanupApi.planExecute(plan.id, plan.confirmToken);
      set({
        executing: true,
        planBusy: false,
        executionLost: false,
        planPollFailures: 0,
        progress: {
          doneItems: 0,
          totalItems: plan.totals.itemCount,
          completedItems: 0,
          skippedItems: 0,
          failedItems: 0,
          freedBytes: 0,
          currentProject: null,
          currentPath: null,
        },
      });
      void get().pollPlanResult(plan.id);
    } catch (error) {
      set({
        planBusy: false,
        planError: {
          code: cleanupErrorCode(error),
          message: cleanupErrorText(error),
        },
      });
    }
  },

  handlePlanProgress(payload) {
    const plan = get().plan;
    if (!plan || payload.plan_id !== plan.id) return;
    set({
      executing: true,
      progress: {
        doneItems: payload.done_items,
        totalItems: payload.total_items,
        completedItems: payload.completed_items,
        skippedItems: payload.skipped_items,
        failedItems: payload.failed_items,
        freedBytes: payload.freed_bytes,
        currentProject: payload.current_project,
        currentPath: payload.current_path,
      },
    });
  },

  async pollPlanResult(planId) {
    try {
      const result = await cleanupApi.planResult(planId);
      if (!result) {
        if (get().planPollFailures !== 0) {
          set({ planPollFailures: 0 });
        }
        return null;
      }
      const plan = get().plan;
      if (plan && plan.id === planId) {
        set({
          result,
          executing: false,
          planBusy: false,
          executionLost: false,
          planPollFailures: 0,
          planError: null,
          selected: new Set<string>(),
        });
        // The backend marks the old scan snapshot stale after execution;
        // reload it (display-only) and let the pages offer a fresh scan.
        void get().refreshAfterMutation();
      }
      return result;
    } catch (error) {
      const plan = get().plan;
      if (plan && plan.id !== planId) return null;
      const code = cleanupErrorCode(error);
      const failures = get().planPollFailures + 1;
      const lost = code === "NOT_FOUND" || failures >= 10;
      set({
        planError: {
          code,
          message: cleanupErrorText(error),
        },
        planPollFailures: failures,
        ...(lost
          ? { executing: false, planBusy: false, executionLost: true }
          : {}),
      });
      return null;
    }
  },

  async cancelPlanExecution() {
    const plan = get().plan;
    if (!plan) return;
    try {
      await cleanupApi.planCancel(plan.id);
    } catch (error) {
      set({
        planError: {
          code: cleanupErrorCode(error),
          message: cleanupErrorText(error),
        },
      });
    }
  },

  closePlan() {
    const { executing, plan, result, executionLost } = get();
    if (executing) return;
    if (plan && !result && !executionLost) {
      // Invalidate an unexecuted plan server-side; ignoring failure is safe
      // because the plan expires automatically and was never run.
      void cleanupApi.planCancel(plan.id).catch(() => undefined);
    }
    set({
      plan: null,
      planDialogOpen: false,
      planBusy: false,
      planError: null,
      progress: null,
      result: null,
      executing: false,
      executionLost: false,
      planPollFailures: 0,
    });
  },

  dismissPlanError() {
    set({ planError: null });
  },

  async loadHistory() {
    set({ historyLoading: true, historyError: null });
    try {
      const history = await cleanupApi.historyList(100);
      set({ history, historyLoading: false });
    } catch (error) {
      set({
        historyLoading: false,
        historyError: cleanupErrorText(error),
      });
    }
  },

  async refreshAfterMutation() {
    await get()
      .refreshStatus()
      .catch(() => undefined);
    try {
      const scan = await cleanupApi.scanResult();
      const normalized = normalizeSnapshot(scan);
      const current = get().scan;
      if (!current || current.scanId === normalized.scanId) {
        set({
          scan: normalized,
          selected: new Set<string>(),
        });
      } else {
        set({ scan: { ...current, stale: true }, selected: new Set<string>() });
      }
    } catch {
      const scan = get().scan;
      if (scan) set({ scan: { ...scan, stale: true }, selected: new Set() });
    }
    void get().loadSettings();
  },

  async loadHistoryDetail(id) {
    if (!id) {
      set({ historyDetailId: null, historyDetail: null });
      return;
    }
    set({
      historyDetailId: id,
      historyDetailLoading: true,
      historyError: null,
    });
    try {
      const detail = await cleanupApi.historyGet(id);
      if (get().historyDetailId !== id) return;
      set({ historyDetail: detail, historyDetailLoading: false });
    } catch (error) {
      if (get().historyDetailId !== id) return;
      set({
        historyDetail: null,
        historyDetailLoading: false,
        historyError: cleanupErrorText(error),
      });
    }
  },

  async saveDevRoots(roots) {
    set({ settingsError: null });
    try {
      const effective = await cleanupApi.devRootsSet(roots);
      scanLoadSeq += 1;
      stopPartialPolling();
      const settings = await cleanupApi.settingsGet();
      set({
        settings,
        scan: null,
        partialScan: null,
        status: null,
        scanLoading: false,
        selected: new Set<string>(),
        inspectorProjectId: null,
        plan: null,
        planDialogOpen: false,
        planError: null,
        result: null,
        progress: null,
        executing: false,
        executionLost: false,
        planPollFailures: 0,
      });
      if (effective.length > 0) {
        await get().startScan();
      }
      return true;
    } catch (error) {
      set({ settingsError: cleanupErrorText(error) });
      return false;
    }
  },

  async saveSettings(input) {
    set({ settingsError: null });
    try {
      const settingsView = await cleanupApi.settingsSet(input);
      const scan = get().scan;
      const keepDaysChanged =
        input.keepDays !== undefined &&
        input.keepDays !== get().settings?.keepDays;
      set({
        settings: settingsView,
        ...(scan && keepDaysChanged
          ? { scan: { ...scan, stale: true }, selected: new Set<string>() }
          : {}),
      });
      return true;
    } catch (error) {
      set({ settingsError: cleanupErrorText(error) });
      return false;
    }
  },

  async addProtection(kind, value, note) {
    set({ settingsError: null });
    try {
      await cleanupApi.protectionsAdd(kind, value, note);
      const protections = await cleanupApi.protectionsList();
      const scan = get().scan;
      set({
        protections,
        ...(scan
          ? { scan: { ...scan, stale: true }, selected: new Set<string>() }
          : {}),
      });
      return true;
    } catch (error) {
      set({ settingsError: cleanupErrorText(error) });
      return false;
    }
  },

  async addProtectionsBatch(entries) {
    set({ settingsError: null });
    let added = 0;
    let duplicates = 0;
    let failed: ApiErrorInfo | null = null;
    const protectionsBefore = get().protections;
    const seen = new Set<string>();
    for (const rule of protectionsBefore?.user ?? []) {
      seen.add(`${rule.kind}\u0000${rule.value}`);
    }
    for (const rule of protectionsBefore?.builtin ?? []) {
      seen.add(`${rule.kind}\u0000${rule.value}`);
    }
    for (const entry of entries) {
      const key = `${entry.kind}\u0000${entry.value}`;
      if (seen.has(key)) {
        duplicates += 1;
        continue;
      }
      try {
        await cleanupApi.protectionsAdd(entry.kind, entry.value, entry.note);
        added += 1;
        seen.add(key);
      } catch (error) {
        const code = cleanupErrorCode(error);
        if (DUPLICATE_PROTECTION_CODES.has(code)) {
          duplicates += 1;
          seen.add(key);
        } else if (!failed) {
          failed = { code, message: cleanupErrorText(error) };
        }
      }
    }
    try {
      const protections = await cleanupApi.protectionsList();
      const scan = get().scan;
      set({
        protections,
        ...(scan
          ? { scan: { ...scan, stale: true }, selected: new Set<string>() }
          : {}),
      });
    } catch (error) {
      if (!failed) {
        failed = {
          code: cleanupErrorCode(error),
          message: cleanupErrorText(error),
        };
      }
      set({ settingsError: cleanupErrorText(error) });
    }
    return { added, duplicates, failed };
  },

  async removeProtection(id) {
    set({ settingsError: null });
    try {
      await cleanupApi.protectionsRemove(id);
      const protections = await cleanupApi.protectionsList();
      const scan = get().scan;
      set({
        protections,
        ...(scan
          ? { scan: { ...scan, stale: true }, selected: new Set<string>() }
          : {}),
      });
    } catch (error) {
      set({ settingsError: cleanupErrorText(error) });
    }
  },

  setDevFilters(patch) {
    set({ devFilters: { ...get().devFilters, ...patch } });
  },

  setDevTab(tab) {
    set({
      devTab: tab,
      selected: new Set<string>(),
      planError: null,
      inspectorProjectId: null,
      inspectorWorktreeId: null,
    });
  },

  setWorktreeMode(mode) {
    set({ worktreeMode: mode, selected: new Set<string>(), planError: null });
  },

  setInspectorProject(id) {
    set({ inspectorProjectId: id });
  },

  setInspectorWorktree(id) {
    set({ inspectorWorktreeId: id });
  },

  setWorktreeQuery(query) {
    set({ worktreeQuery: query });
  },

  setWorktreeStatus(status) {
    set({ worktreeStatus: status });
  },

  setWorktreeSort(sort) {
    set({ worktreeSort: sort });
  },

  toggleRepoExpanded(repoKey, open) {
    const expandedRepos = { ...get().expandedRepos };
    const next = open ?? !expandedRepos[repoKey];
    expandedRepos[repoKey] = next;
    set({ expandedRepos });
  },

  setDevScrollTop(top) {
    set({ devScrollTop: top });
  },
}));
