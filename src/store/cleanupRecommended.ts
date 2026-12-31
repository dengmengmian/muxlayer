// "Clean recommended" coordination for the overview: combines a regular
// developer cleanup plan (direct delete) and a smart-cleanup file plan
// (quarantine) into one review-confirm flow using the existing backend plan
// execution, validation and history pipelines.

import { create } from "zustand";
import { cleanupApi, cleanupErrorText } from "@/lib/cleanupApi";
import { cleanupR3Api } from "@/lib/cleanupR3Api";
import { useCleanup } from "@/store/cleanup";
import { useCleanupR3 } from "@/store/cleanupR3";
import type { ExecutionResultView, PlanView } from "@/types/cleanup";
import type { FilePlanResult, FilePlanView } from "@/types/cleanupR3";

export type RecommendedStage = "confirm" | "executing" | "done";

interface RecommendedState {
  open: boolean;
  preparing: boolean;
  stage: RecommendedStage;
  devPlan: PlanView | null;
  smartPlan: FilePlanView | null;
  devResult: ExecutionResultView | null;
  smartResult: FilePlanResult | null;
  devError: string | null;
  smartError: string | null;
  devUnknown: boolean;
  smartUnknown: boolean;
  smartDeferred: boolean;
  cancelRequested: boolean;
  error: string | null;
  review(): Promise<void>;
  confirm(): Promise<void>;
  cancelExecution(): Promise<void>;
  retryResults(): Promise<void>;
  close(): void;
}

let runToken = 0;

function sleep(ms: number) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

function defaultDevCandidateIds(): string[] {
  const scan = useCleanup.getState().scan;
  if (!scan) return [];
  const ids = new Set<string>();
  for (const project of scan.projects) {
    for (const profile of project.rust?.profiles ?? []) {
      for (const row of profile.rows) {
        if (
          row.defaultSelected &&
          row.status === "cleanable" &&
          row.candidateId
        ) {
          ids.add(row.candidateId);
        }
      }
    }
    for (const asset of project.assets ?? []) {
      if (
        asset.cleanable &&
        asset.defaultSelected &&
        asset.scope === "project"
      ) {
        ids.add(asset.id);
      }
    }
  }
  for (const cache of scan.globalCaches) {
    if (cache.cleanable && cache.candidateId && !cache.requiresNetwork) {
      ids.add(cache.candidateId);
    }
  }
  return [...ids];
}

function defaultSmartIds(): string[] {
  const view = useCleanupR3.getState().smart;
  if (!view?.scan || view.stale) return [];
  return view.scan.items
    .filter(
      (i) => i.defaultSelected && i.selectable && !i.blocked && !i.protected
    )
    .map((i) => i.id);
}

async function pollDevResult(
  planId: string
): Promise<ExecutionResultView | null> {
  // Large cleanups (many Rust incremental units) can legitimately run for
  // minutes; keep polling until the authoritative result appears.
  for (let i = 0; i < 1500; i += 1) {
    try {
      const result = await cleanupApi.planResult(planId);
      if (result) return result;
    } catch {
      // keep polling; unknown state is handled only after the bound
    }
    await sleep(400);
  }
  return null;
}

async function pollSmartResult(planId: string): Promise<FilePlanResult | null> {
  for (let i = 0; i < 1500; i += 1) {
    try {
      const result = await cleanupR3Api.filePlanResult(planId);
      if (result) return result;
    } catch {
      // keep polling; unknown state is handled only after the bound
    }
    await sleep(400);
  }
  return null;
}

async function refreshAfterCleanup() {
  const dev = useCleanup.getState();
  const r3 = useCleanupR3.getState();
  const diskMod = await import("@/store/cleanupDisk");
  diskMod.useCleanupDisk.getState().refreshAfterMutation();
  await Promise.allSettled([
    r3.loadOverview(),
    r3.loadQuarantine(),
    dev.loadHistory(),
    dev.refreshAfterMutation(),
  ]);
  if (r3.smart) void r3.loadSmartView();
  if (r3.leftovers) void r3.loadLeftovers();
  if (r3.apps?.loaded) void r3.loadApps(false);
}

export const useRecommendedCleanup = create<RecommendedState>((set, get) => ({
  open: false,
  preparing: false,
  stage: "confirm",
  devPlan: null,
  smartPlan: null,
  devResult: null,
  smartResult: null,
  devError: null,
  smartError: null,
  devUnknown: false,
  smartUnknown: false,
  smartDeferred: false,
  cancelRequested: false,
  error: null,

  async review() {
    if (get().preparing) return;
    runToken += 1;
    set({
      preparing: true,
      error: null,
      devError: null,
      smartError: null,
      devUnknown: false,
      smartUnknown: false,
      smartDeferred: false,
      devPlan: null,
      smartPlan: null,
      devResult: null,
      smartResult: null,
      cancelRequested: false,
      stage: "confirm",
    });
    const errors: string[] = [];
    const { scan, status } = useCleanup.getState();
    const devUsable =
      !!scan && !scan.historical && !scan.stale && status?.state !== "running";
    const devIds = devUsable ? defaultDevCandidateIds() : [];
    const smartIds = defaultSmartIds();
    let devPlan: PlanView | null = null;
    let smartPlan: FilePlanView | null = null;
    if (devIds.length > 0) {
      try {
        devPlan = await cleanupApi.planCreate(devIds);
      } catch (e) {
        errors.push(cleanupErrorText(e));
      }
    }
    if (smartIds.length > 0) {
      try {
        smartPlan = await cleanupR3Api.smartPlanCreate(smartIds);
      } catch (e) {
        errors.push(cleanupErrorText(e));
      }
    }
    if (!devPlan && !smartPlan) {
      set({
        preparing: false,
        open: false,
        error:
          errors[0] ??
          (devUsable ? "cleanup.r8.rec.empty" : "cleanup.r8.rec.stale"),
      });
      return;
    }
    set({
      preparing: false,
      open: true,
      devPlan,
      smartPlan,
      error: errors.length ? errors.join("；") : null,
    });
  },

  async confirm() {
    const state = get();
    if (state.stage !== "confirm" || (!state.devPlan && !state.smartPlan)) {
      return;
    }
    const token = ++runToken;
    set({
      stage: "executing",
      cancelRequested: false,
      devError: null,
      smartError: null,
      devUnknown: false,
      smartUnknown: false,
      smartDeferred: false,
    });
    let devResult: ExecutionResultView | null = null;
    let smartResult: FilePlanResult | null = null;
    // 1. Developer cleanup (direct delete) first, then the smart file plan
    //    (quarantine). Both share the backend global execution lock, so they
    //    must run sequentially and each waits for its real result.
    const devPlan = state.devPlan;
    if (devPlan) {
      try {
        await cleanupApi.planExecute(devPlan.id, devPlan.confirmToken);
        devResult = await pollDevResult(devPlan.id);
        if (!devResult) {
          set({ devUnknown: true });
        }
      } catch (e) {
        const message = cleanupErrorText(e);
        set({ devError: message });
        // It may still have started; try to fetch the authoritative result.
        devResult = await pollDevResult(devPlan.id);
        if (devResult) set({ devError: null });
      }
    }
    if (token !== runToken) return;
    const smartPlan = state.smartPlan;
    if (smartPlan) {
      if (get().devUnknown) {
        // Do not start the quarantine plan while the previous dev plan may
        // still hold the global execution lock; retry can run it later.
        set({ smartDeferred: true });
      } else {
        try {
          await cleanupR3Api.filePlanExecute(smartPlan.id, smartPlan.token);
          smartResult = await pollSmartResult(smartPlan.id);
          if (!smartResult) {
            set({ smartUnknown: true });
          }
        } catch (e) {
          const message = cleanupErrorText(e);
          set({ smartError: message });
          smartResult = await pollSmartResult(smartPlan.id);
          if (smartResult) set({ smartError: null });
        }
      }
    }
    if (token !== runToken) return;
    set({
      devResult,
      smartResult,
      stage: "done",
    });
    void refreshAfterCleanup();
  },

  async cancelExecution() {
    const { devPlan, smartPlan, stage } = get();
    if (stage !== "executing") return;
    set({ cancelRequested: true });
    try {
      if (devPlan) await cleanupApi.planCancel(devPlan.id);
    } catch {
      // Final result polling still observes completion.
    }
    try {
      if (smartPlan) await cleanupR3Api.filePlanCancel(smartPlan.id);
    } catch {
      // Final result polling still observes completion.
    }
  },

  async retryResults() {
    const { devPlan, smartPlan } = get();
    set({ devError: null, smartError: null });
    if (devPlan && !get().devResult) {
      try {
        const result = await cleanupApi.planResult(devPlan.id);
        if (result) {
          set({ devResult: result, devUnknown: false });
        } else {
          set({ devUnknown: true });
        }
      } catch (e) {
        set({ devUnknown: true, devError: cleanupErrorText(e) });
      }
    }
    if (smartPlan && !get().smartResult) {
      if (get().smartDeferred) {
        if (get().devResult) {
          try {
            await cleanupR3Api.filePlanExecute(smartPlan.id, smartPlan.token);
            const result = await pollSmartResult(smartPlan.id);
            if (result) {
              set({
                smartResult: result,
                smartUnknown: false,
                smartDeferred: false,
                smartError: null,
              });
            } else {
              set({ smartUnknown: true });
            }
          } catch (e) {
            set({ smartError: cleanupErrorText(e) });
            const result = await cleanupR3Api
              .filePlanResult(smartPlan.id)
              .catch(() => null);
            if (result) {
              set({
                smartResult: result,
                smartUnknown: false,
                smartDeferred: false,
                smartError: null,
              });
            }
          }
        }
      } else {
        try {
          const result = await cleanupR3Api.filePlanResult(smartPlan.id);
          if (result) {
            set({ smartResult: result, smartUnknown: false });
          } else {
            set({ smartUnknown: true });
          }
        } catch (e) {
          set({ smartUnknown: true, smartError: cleanupErrorText(e) });
        }
      }
    }
    if (get().devResult || get().smartResult) {
      void refreshAfterCleanup();
    }
  },

  close() {
    const { stage, devPlan, smartPlan } = get();
    if (stage === "executing") return;
    runToken += 1;
    if (stage === "confirm") {
      if (devPlan)
        void cleanupApi.planCancel(devPlan.id).catch(() => undefined);
      if (smartPlan)
        void cleanupR3Api.filePlanCancel(smartPlan.id).catch(() => undefined);
    }
    set({
      open: false,
      stage: "confirm",
      devPlan: null,
      smartPlan: null,
      devResult: null,
      smartResult: null,
      devError: null,
      smartError: null,
      devUnknown: false,
      smartUnknown: false,
      cancelRequested: false,
      error: null,
    });
  },
}));

export function resetRecommendedForTests() {
  runToken += 1;
  useRecommendedCleanup.setState({
    open: false,
    preparing: false,
    stage: "confirm",
    devPlan: null,
    smartPlan: null,
    devResult: null,
    smartResult: null,
    devError: null,
    smartError: null,
    devUnknown: false,
    smartUnknown: false,
    cancelRequested: false,
    error: null,
  });
}
