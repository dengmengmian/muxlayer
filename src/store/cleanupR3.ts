import { create } from "zustand";
import { appErrorCode, appErrorText, cleanupR3Api } from "@/lib/cleanupR3Api";
import { globalPlanCreate } from "@/lib/cleanupUnifiedApi";
import { useCleanup } from "@/store/cleanup";
import { preferRecommendedSelection } from "@/lib/cleanupPrefs";
import type {
  AppInfo,
  AssociationView,
  FilePlanOutcome,
  FilePlanResult,
  FilePlanView,
  LeftoverView,
  OverviewView,
  QuarantineListView,
  SmartView,
  StartupView,
} from "@/types/cleanupR3";

export interface ApiErrorInfo {
  code: string;
  message: string;
}

export function bundleSelectable(
  app: import("@/types/cleanupR3").AppInfo,
  scan: import("@/types/cleanupR3").AssociationScan | null
): boolean {
  if (
    app.isSystem ||
    app.isSelf ||
    app.protected ||
    app.officialUninstall ||
    app.incompleteBundle
  ) {
    return false;
  }
  if (!scan) return false;
  return scan.runningKnown && !scan.appRunning;
}

export type AppMode = "normal" | "deep" | "custom";

interface R3State {
  overview: OverviewView | null;
  overviewLoading: boolean;
  overviewError: string | null;

  apps: Awaited<ReturnType<typeof cleanupR3Api.appsView>> | null;
  appsLoading: boolean;
  appsError: string | null;
  assoc: AssociationView | null;
  assocLoading: boolean;
  assocError: string | null;
  assocAppId: string | null;
  appMode: AppMode;
  bundleSelected: boolean;
  assocSelected: Set<string>;

  leftovers: LeftoverView | null;
  leftoversLoading: boolean;
  leftoversError: string | null;
  leftoversSelected: Set<string>;

  smart: SmartView | null;
  smartLoading: boolean;
  smartError: string | null;
  smartSelected: Set<string>;
  smartSelScanId: string | null;

  startup: StartupView | null;
  startupLoading: boolean;
  startupError: string | null;

  quarantine: QuarantineListView | null;
  quarantineLoading: boolean;
  quarantineError: string | null;
  quarantineSelected: Set<string>;
  restoringId: string | null;

  filePlan: FilePlanView | null;
  filePlanOpen: boolean;
  filePlanBusy: boolean;
  filePlanError: ApiErrorInfo | null;
  filePlanExecuting: boolean;
  filePlanResult: FilePlanResult | null;
  filePlanPollFailures: number;
  filePlanCancelRequested: boolean;
  filePlanUnknown: boolean;

  loadOverview(): Promise<void>;
  loadApps(force?: boolean): Promise<void>;
  enrichApps(appIds: string[]): Promise<void>;
  openApp(appId: string): Promise<void>;
  scanAssociations(appId: string): Promise<void>;
  setAppMode(mode: AppMode): void;
  setBundleSelected(checked: boolean): void;
  toggleAssoc(id: string, checked: boolean): void;
  selectRelatedFilesOnly(): void;
  createAppPlan(): Promise<void>;

  loadLeftovers(): Promise<void>;
  toggleLeftover(id: string, checked: boolean): void;
  selectAllLeftovers(): void;
  clearLeftovers(): void;
  createLeftoversPlan(): Promise<void>;

  loadSmartView(): Promise<void>;
  startSmartScan(): Promise<void>;
  cancelSmartScan(): Promise<void>;
  toggleSmart(id: string, checked: boolean): void;
  selectSmartCategory(category: string, checked: boolean): void;
  selectSmartRecommended(): void;
  clearSmartSelection(): void;
  createSmartPlan(): Promise<void>;
  purgeTrash(
    confirm: boolean
  ): Promise<import("@/types/cleanupR3").TrashPurgeHistory | null>;

  loadStartup(): Promise<void>;
  openLoginItemsSettings(): Promise<void>;

  loadQuarantine(): Promise<void>;
  loadMoreQuarantine(): Promise<void>;
  toggleQuarantine(id: string, checked: boolean): void;
  clearQuarantineSelection(): void;
  restoreQuarantine(entryId: string): Promise<boolean>;
  createPurgePlan(ids?: string[]): Promise<void>;

  setFilePlan(plan: FilePlanView): void;
  closeFilePlan(): void;
  confirmFilePlan(): Promise<void>;
  cancelFilePlanExecution(): Promise<void>;
  pollFilePlanResult(planId: string): Promise<void>;
  retryFilePlanResult(): Promise<void>;
  clearFilePlanError(): void;
}

function errorInfo(e: unknown): ApiErrorInfo {
  return { code: appErrorCode(e), message: appErrorText(e) };
}

function pruneSet(sel: Set<string>, valid: Set<string>): Set<string> {
  const next = new Set<string>();
  for (const id of sel) if (valid.has(id)) next.add(id);
  return next;
}

let filePlanPollTimer: ReturnType<typeof setTimeout> | null = null;

// Response attribution guards (A -> B -> B returns -> A returns keeps B).
let overviewSeq = 0;
let appsSeq = 0;
let leftoversSeq = 0;
let smartSeq = 0;
let quarantineSeq = 0;
let startupSeq = 0;

export const useCleanupR3 = create<R3State>((set, get) => ({
  overview: null,
  overviewLoading: false,
  overviewError: null,

  apps: null,
  appsLoading: false,
  appsError: null,
  assoc: null,
  assocLoading: false,
  assocError: null,
  assocAppId: null,
  appMode: "normal",
  bundleSelected: false,
  assocSelected: new Set<string>(),

  leftovers: null,
  leftoversLoading: false,
  leftoversError: null,
  leftoversSelected: new Set<string>(),

  smart: null,
  smartLoading: false,
  smartError: null,
  smartSelected: new Set<string>(),
  smartSelScanId: null,

  startup: null,
  startupLoading: false,
  startupError: null,

  quarantine: null,
  quarantineLoading: false,
  quarantineError: null,
  quarantineSelected: new Set<string>(),
  restoringId: null,

  filePlan: null,
  filePlanOpen: false,
  filePlanBusy: false,
  filePlanError: null,
  filePlanExecuting: false,
  filePlanResult: null,
  filePlanPollFailures: 0,
  filePlanCancelRequested: false,
  filePlanUnknown: false,

  async loadOverview() {
    const seq = ++overviewSeq;
    set({ overviewLoading: true, overviewError: null });
    try {
      const overview = await cleanupR3Api.overview();
      if (seq !== overviewSeq) return;
      set({ overview, overviewLoading: false });
    } catch (e) {
      if (seq !== overviewSeq) return;
      set({ overviewError: appErrorText(e), overviewLoading: false });
    }
  },

  async loadApps(force = false) {
    const seq = ++appsSeq;
    set({ appsLoading: true, appsError: null });
    try {
      // Show the lightweight list immediately; signature/Spotlight metadata
      // is enriched on demand for visible rows (never block page entry on
      // per-application codesign/mdls probes).
      let apps = force ? null : await cleanupR3Api.appsView();
      if (!apps || !apps.loaded) {
        apps = await cleanupR3Api.appsRefreshLight();
      } else if (force) {
        apps = await cleanupR3Api.appsRefreshLight();
      }
      if (seq !== appsSeq) return;
      set({ apps, appsLoading: false });
    } catch (e) {
      if (seq !== appsSeq) return;
      set({ appsError: appErrorText(e), appsLoading: false });
    }
  },

  async enrichApps(appIds) {
    if (appIds.length === 0) return;
    try {
      const updated = await cleanupR3Api.appsEnrich(appIds);
      const current = get().apps;
      if (!current) {
        set({ apps: updated });
        return;
      }
      const byId = new Map(updated.apps.map((a) => [a.id, a]));
      set({
        apps: {
          ...current,
          apps: current.apps.map((a) => byId.get(a.id) ?? a),
          enriched: current.enriched || updated.enriched,
          stale: updated.stale,
        },
      });
    } catch {
      // Enrichment is best-effort UI metadata; failures stay "discovered".
    }
  },

  async openApp(appId) {
    const apps = get().apps;
    // If associations for this app were already cached in backend, scan again
    // to keep the view fresh; cheap relative to uninstall itself.
    void apps;
    set({
      assocAppId: appId,
      assoc: null,
      assocError: null,
      appMode: "normal",
      bundleSelected: false,
      assocSelected: new Set(),
    });
    await get().scanAssociations(appId);
  },

  async scanAssociations(appId) {
    set({ assocLoading: true, assocError: null, assocAppId: appId });
    try {
      const assoc = await cleanupR3Api.appsAssociations(appId);
      const deepItems = new Set(
        assoc.scan.items
          .filter(
            (i) =>
              i.defaultSelectedDeep && i.selectable && !assoc.scan.appRunning
          )
          .map((i) => i.id)
      );
      const mode = get().appMode;
      const canBundle = bundleSelectable(assoc.app, assoc.scan);
      // Normal mode means "remove the app bundle only"; deep mode adds the
      // deep-default related items. Both must start with the bundle selected
      // so the primary action is consistent with the highlighted mode.
      const bundleSelected =
        (mode === "normal" || mode === "deep") && canBundle;
      set({
        assoc,
        assocLoading: false,
        assocSelected: mode === "deep" ? deepItems : new Set<string>(),
        bundleSelected,
      });
    } catch (e) {
      set({ assocError: appErrorText(e), assocLoading: false });
    }
  },

  setAppMode(mode) {
    const { assoc } = get();
    if (!assoc) {
      set({ appMode: mode });
      return;
    }
    const app = assoc.app;
    const canBundle = bundleSelectable(app, assoc.scan);
    if (mode === "normal") {
      set({
        appMode: mode,
        bundleSelected: canBundle,
        assocSelected: new Set<string>(),
      });
    } else if (mode === "deep") {
      const deep = new Set(
        assoc.scan.items
          .filter(
            (i) =>
              i.defaultSelectedDeep && i.selectable && !assoc.scan.appRunning
          )
          .map((i) => i.id)
      );
      set({
        appMode: mode,
        bundleSelected: canBundle,
        assocSelected: deep,
      });
    } else {
      set({ appMode: mode });
    }
  },

  setBundleSelected(checked) {
    const { assoc } = get();
    if (!assoc) return;
    if (checked && !bundleSelectable(assoc.app, assoc.scan)) return;
    set({ bundleSelected: checked, appMode: "custom" });
  },

  toggleAssoc(id, checked) {
    const { assoc, assocSelected } = get();
    if (!assoc) return;
    const item = assoc.scan.items.find((i) => i.id === id);
    if (!item || !item.selectable || assoc.scan.appRunning) return;
    const next = new Set(assocSelected);
    if (checked) next.add(id);
    else next.delete(id);
    set({ assocSelected: next, appMode: "custom" });
  },

  selectRelatedFilesOnly() {
    const { assoc } = get();
    if (!assoc) return;
    set({ bundleSelected: false, appMode: "custom" });
  },

  async createAppPlan() {
    const { assoc, assocAppId, bundleSelected, assocSelected } = get();
    if (!assoc || !assocAppId) return;
    const itemIds: string[] = [];
    if (bundleSelected) itemIds.push(`bundle:${assocAppId}`);
    for (const id of assocSelected) itemIds.push(id);
    if (itemIds.length === 0) return;
    set({ filePlanBusy: true, filePlanError: null });
    try {
      const plan = await cleanupR3Api.appsPlanCreate({
        appId: assocAppId,
        itemIds,
      });
      set({ filePlanBusy: false });
      get().setFilePlan(plan);
    } catch (e) {
      set({ filePlanBusy: false, filePlanError: errorInfo(e) });
    }
  },

  async loadLeftovers() {
    const seq = ++leftoversSeq;
    set({ leftoversLoading: true, leftoversError: null });
    try {
      const view = await cleanupR3Api.leftoversScan();
      if (seq !== leftoversSeq) return;
      const valid = new Set(
        view.scan.items.filter((i) => i.selectable).map((i) => i.id)
      );
      set({
        leftovers: view,
        leftoversLoading: false,
        leftoversSelected: pruneSet(get().leftoversSelected, valid),
      });
    } catch (e) {
      if (seq !== leftoversSeq) return;
      set({ leftoversError: appErrorText(e), leftoversLoading: false });
    }
  },

  toggleLeftover(id, checked) {
    const view = get().leftovers;
    if (!view) return;
    const item = view.scan.items.find((i) => i.id === id);
    if (!item || !item.selectable) return;
    const next = new Set(get().leftoversSelected);
    if (checked) next.add(id);
    else next.delete(id);
    set({ leftoversSelected: next });
  },

  selectAllLeftovers() {
    const view = get().leftovers;
    if (!view) return;
    set({
      leftoversSelected: new Set(
        view.scan.items
          .filter(
            (i) =>
              i.selectable && i.accessible && !i.protected && !i.systemLevel
          )
          .map((i) => i.id)
      ),
    });
  },

  clearLeftovers() {
    set({ leftoversSelected: new Set<string>() });
  },

  async createLeftoversPlan() {
    const ids = [...get().leftoversSelected];
    if (ids.length === 0) return;
    set({ filePlanBusy: true, filePlanError: null });
    try {
      const plan = await cleanupR3Api.leftoversPlanCreate(ids);
      set({ filePlanBusy: false });
      set({ leftoversSelected: new Set<string>() });
      get().setFilePlan(plan);
    } catch (e) {
      set({ filePlanBusy: false, filePlanError: errorInfo(e) });
    }
  },

  async loadSmartView() {
    const seq = ++smartSeq;
    set({ smartLoading: true, smartError: null });
    try {
      const view = await cleanupR3Api.smartView();
      if (seq !== smartSeq) return;
      const valid = new Set(
        (view.scan?.items ?? [])
          .filter((i) => i.selectable && !i.blocked && !i.protected)
          .map((i) => i.id)
      );
      let selected = get().smartSelected;
      let selScanId = get().smartSelScanId;
      if (view.scan && view.scan.scanId !== selScanId) {
        // New scan: start from rule defaults unless the user turned off
        // automatic recommended selection; stale selections never carry over.
        selected = preferRecommendedSelection()
          ? new Set(
              view.scan.items
                .filter(
                  (i) =>
                    i.defaultSelected &&
                    i.selectable &&
                    !i.blocked &&
                    !i.protected
                )
                .map((i) => i.id)
            )
          : new Set<string>();
        selScanId = view.scan.scanId;
      } else {
        selected = pruneSet(selected, valid);
      }
      set({
        smart: view,
        smartLoading: false,
        smartSelected: selected,
        smartSelScanId: selScanId,
      });
    } catch (e) {
      if (seq !== smartSeq) return;
      set({ smartError: appErrorText(e), smartLoading: false });
    }
  },

  async cancelSmartScan() {
    try {
      await cleanupR3Api.smartScanCancel();
    } catch {
      // Polling observes the final cancelled state.
    }
  },

  async startSmartScan() {
    set({ smartError: null, smartLoading: true });
    try {
      await cleanupR3Api.smartScanStart();
      await new Promise((r) => setTimeout(r, 350));
      for (;;) {
        const status = await cleanupR3Api.smartScanStatus();
        if (status.state !== "running") break;
        await new Promise((r) => setTimeout(r, 300));
      }
      await get().loadSmartView();
    } catch (e) {
      set({ smartError: appErrorText(e), smartLoading: false });
    }
  },

  toggleSmart(id, checked) {
    const view = get().smart;
    if (!view?.scan) return;
    const item = view.scan.items.find((i) => i.id === id);
    if (!item || !item.selectable || item.blocked || item.protected) return;
    const next = new Set(get().smartSelected);
    if (checked) next.add(id);
    else next.delete(id);
    set({ smartSelected: next });
  },

  selectSmartCategory(category, checked) {
    const view = get().smart;
    if (!view?.scan) return;
    const next = new Set(get().smartSelected);
    for (const item of view.scan.items) {
      if (item.category !== category) continue;
      if (!item.selectable || item.blocked || item.protected) continue;
      // Only default-selected (recommended) items are included by category
      // select-all; manual-confirmation categories require per-item ticks.
      if (checked) {
        if (item.defaultSelected) next.add(item.id);
      } else if (item.defaultSelected) {
        next.delete(item.id);
      }
    }
    set({ smartSelected: next });
  },

  selectSmartRecommended() {
    const view = get().smart;
    if (!view?.scan) return;
    set({
      smartSelected: new Set(
        view.scan.items
          .filter(
            (i) =>
              i.defaultSelected && i.selectable && !i.blocked && !i.protected
          )
          .map((i) => i.id)
      ),
    });
  },

  clearSmartSelection() {
    set({ smartSelected: new Set<string>() });
  },

  async createSmartPlan() {
    const ids = [...get().smartSelected];
    if (ids.length === 0) return;
    set({ filePlanBusy: true, filePlanError: null });
    try {
      // Route the module entry through the unified global candidate plan so
      // protection/keep-copy/dedup rules are enforced identically everywhere.
      const plan = await globalPlanCreate(ids.map((id) => `smart:${id}`));
      set({ filePlanBusy: false });
      get().setFilePlan(plan);
    } catch (e) {
      set({ filePlanBusy: false, filePlanError: errorInfo(e) });
    }
  },

  async purgeTrash(confirm) {
    set({ filePlanBusy: true, filePlanError: null });
    try {
      const result = await cleanupR3Api.trashPurge(confirm);
      set({ filePlanBusy: false });
      await get().loadSmartView();
      await get().loadOverview();
      void useCleanup.getState().loadHistory();
      return result;
    } catch (e) {
      set({ filePlanBusy: false, filePlanError: errorInfo(e) });
      return null;
    }
  },

  async loadStartup() {
    const seq = ++startupSeq;
    set({ startupLoading: true, startupError: null });
    try {
      const startup = await cleanupR3Api.startupScan();
      if (seq !== startupSeq) return;
      set({ startup, startupLoading: false });
    } catch (e) {
      if (seq !== startupSeq) return;
      set({ startupError: appErrorText(e), startupLoading: false });
    }
  },

  async openLoginItemsSettings() {
    await cleanupR3Api.startupOpenLoginItems();
  },

  async loadQuarantine() {
    const seq = ++quarantineSeq;
    set({ quarantineLoading: true, quarantineError: null });
    try {
      const quarantine = await cleanupR3Api.quarantineList(0, 200);
      if (seq !== quarantineSeq) return;
      const valid = new Set(
        quarantine.entries
          .filter((e) => e.recoverable || e.state === "quarantined")
          .map((e) => e.entryId)
      );
      set({
        quarantine,
        quarantineLoading: false,
        quarantineSelected: pruneSet(get().quarantineSelected, valid),
      });
    } catch (e) {
      if (seq !== quarantineSeq) return;
      set({ quarantineError: appErrorText(e), quarantineLoading: false });
    }
  },

  async loadMoreQuarantine() {
    const current = get().quarantine;
    if (!current || get().quarantineLoading) return;
    const seq = ++quarantineSeq;
    set({ quarantineLoading: true, quarantineError: null });
    try {
      const next = await cleanupR3Api.quarantineList(
        current.entries.length,
        200
      );
      if (seq !== quarantineSeq) return;
      const entries = [...current.entries, ...next.entries];
      set({
        quarantine: {
          ...next,
          entries,
          count: entries.length,
          activeCount: next.activeCount,
          activeBytes: next.activeBytes,
          autoPurgeDays: current.autoPurgeDays,
        },
        quarantineLoading: false,
      });
    } catch (e) {
      if (seq !== quarantineSeq) return;
      set({ quarantineError: appErrorText(e), quarantineLoading: false });
    }
  },

  toggleQuarantine(id, checked) {
    const view = get().quarantine;
    if (!view) return;
    const entry = view.entries.find((e) => e.entryId === id);
    if (!entry || entry.state !== "quarantined") return;
    const next = new Set(get().quarantineSelected);
    if (checked) next.add(id);
    else next.delete(id);
    set({ quarantineSelected: next });
  },

  clearQuarantineSelection() {
    set({ quarantineSelected: new Set<string>() });
  },

  async restoreQuarantine(entryId) {
    set({ restoringId: entryId, quarantineError: null });
    try {
      await cleanupR3Api.quarantineRestore(entryId);
      set({ restoringId: null });
      await get().loadQuarantine();
      await get().loadOverview();
      void useCleanup.getState().loadHistory();
      return true;
    } catch (e) {
      const failure = appErrorText(e);
      // loadQuarantine clears stale errors, so refresh first and keep the
      // concrete failure reason afterwards for the toast and inline notice.
      await get().loadQuarantine();
      set({ restoringId: null, quarantineError: failure });
      return false;
    }
  },

  async createPurgePlan(idsOverride?: string[]) {
    const ids = idsOverride ? [...idsOverride] : [...get().quarantineSelected];
    if (ids.length === 0) return;
    set({ filePlanBusy: true, filePlanError: null });
    try {
      const plan = await cleanupR3Api.quarantinePurgeCreate(ids);
      set({ filePlanBusy: false });
      get().setFilePlan(plan);
    } catch (e) {
      set({ filePlanBusy: false, filePlanError: errorInfo(e) });
    }
  },

  setFilePlan(plan) {
    if (filePlanPollTimer) {
      clearTimeout(filePlanPollTimer);
      filePlanPollTimer = null;
    }
    set({
      filePlan: plan,
      filePlanOpen: true,
      filePlanError: null,
      filePlanExecuting: false,
      filePlanResult: null,
      filePlanPollFailures: 0,
      filePlanCancelRequested: false,
      filePlanUnknown: false,
    });
  },

  closeFilePlan() {
    if (get().filePlanExecuting) return;
    if (filePlanPollTimer) {
      clearTimeout(filePlanPollTimer);
      filePlanPollTimer = null;
    }
    set({
      filePlanOpen: false,
      filePlan: null,
      filePlanResult: null,
      filePlanError: null,
      filePlanCancelRequested: false,
      filePlanUnknown: false,
    });
  },

  async confirmFilePlan() {
    const { filePlan, filePlanExecuting, filePlanUnknown, filePlanResult } =
      get();
    if (!filePlan || filePlanExecuting || filePlanUnknown || filePlanResult)
      return;
    set({ filePlanBusy: true, filePlanError: null });
    try {
      await cleanupR3Api.filePlanExecute(filePlan.id, filePlan.token);
      set({
        filePlanBusy: false,
        filePlanExecuting: true,
        filePlanUnknown: false,
        filePlanPollFailures: 0,
      });
      void get().pollFilePlanResult(filePlan.id);
    } catch (e) {
      set({ filePlanBusy: false, filePlanError: errorInfo(e) });
    }
  },

  async cancelFilePlanExecution() {
    const plan = get().filePlan;
    if (!plan) return;
    set({ filePlanCancelRequested: true });
    try {
      await cleanupR3Api.filePlanCancel(plan.id);
    } catch {
      // Cancel may race with completion; polling observes the final state.
    }
  },

  async pollFilePlanResult(planId) {
    const run = async () => {
      const state = get();
      if (!state.filePlan || state.filePlan.id !== planId) return;
      try {
        const result = await cleanupR3Api.filePlanResult(planId);
        if (result) {
          set({
            filePlanResult: result,
            filePlanExecuting: false,
            filePlanPollFailures: 0,
            filePlanCancelRequested: false,
            filePlanUnknown: false,
          });
          // Cross-module refresh lives here (not in a dialog effect) so it
          // still runs if the dialog unmounted or the route changed.
          void get().loadQuarantine();
          void get().loadOverview();
          void useCleanup.getState().refreshAfterMutation();
          void useCleanup.getState().loadHistory();
          if (get().smart) void get().loadSmartView();
          if (get().leftovers) void get().loadLeftovers();
          const apps = get().apps;
          if (apps?.loaded) void get().loadApps(false);
          // Rejections inside the dynamic import are not expected (module is
          // bundled); keep refresh best-effort and non-blocking.
          void import("@/store/cleanupDisk")
            .then((m) => m.useCleanupDisk.getState().refreshAfterMutation())
            .catch(() => undefined);
          return;
        }
        set({ filePlanPollFailures: 0 });
        filePlanPollTimer = setTimeout(() => void run(), 280);
      } catch (e) {
        const info = errorInfo(e);
        const failures = get().filePlanPollFailures + 1;
        if (info.code === "NOT_FOUND" || failures >= 20) {
          // The plan may have run; never return to a re-confirmable state.
          set({
            filePlanExecuting: false,
            filePlanUnknown: true,
            filePlanError: info,
            filePlanPollFailures: failures,
          });
          return;
        }
        set({ filePlanPollFailures: failures });
        filePlanPollTimer = setTimeout(() => void run(), 500);
      }
    };
    void run();
  },

  async retryFilePlanResult() {
    const plan = get().filePlan;
    if (!plan) return;
    set({
      filePlanError: null,
      filePlanExecuting: true,
      filePlanUnknown: false,
      filePlanPollFailures: 0,
    });
    await get().pollFilePlanResult(plan.id);
  },

  clearFilePlanError() {
    set({ filePlanError: null });
  },
}));

export function outcomeTone(
  status: string
): "live" | "warn" | "bad" | "neutral" | "wait" {
  switch (status) {
    case "completed":
      return "live";
    case "partially_completed":
    case "skipped":
    case "blocked":
      return "warn";
    case "failed":
      return "bad";
    case "cancelled":
    case "interrupted":
      return "wait";
    default:
      return "neutral";
  }
}

export function outcomeLabelKey(status: string): string {
  switch (status) {
    case "completed":
      return "cleanup.r3.outcome.completed";
    case "partially_completed":
      return "cleanup.r3.outcome.partially_completed";
    case "skipped":
      return "cleanup.r3.outcome.skipped";
    case "blocked":
      return "cleanup.r3.outcome.blocked";
    case "failed":
      return "cleanup.r3.outcome.failed";
    case "cancelled":
      return "cleanup.r3.outcome.cancelled";
    default:
      return "cleanup.r3.outcome.failed";
  }
}

export type { AppInfo, FilePlanOutcome };
