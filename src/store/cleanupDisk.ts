import { create } from "zustand";
import { appErrorText, cleanupR3Api } from "@/lib/cleanupR3Api";
import { useCleanupR3 } from "@/store/cleanupR3";
import type {
  DiskNodeResponse,
  DiskStateView,
  DupRemovalRequest,
  IncrementalRefreshResult,
  DupesView,
  LargeQuery,
  LargeView,
  ScanScope,
  ScopeInfoView,
  VolumeView,
} from "@/types/cleanupR3";

const DEFAULT_SCOPE: ScanScope = {
  kind: "entireMac",
  volumes: [],
  directories: [],
  exclusions: [],
};

interface DiskState {
  scanScope: ScanScope;
  scopeInfo: ScopeInfoView | null;
  scopeVolumes: VolumeView[];
  scopeLoaded: boolean;
  scopeLoading: boolean;
  scopeError: string | null;
  loadScope(): Promise<void>;
  setScopeDraft(scope: ScanScope): void;
  saveScope(scope: ScanScope): Promise<boolean>;
  loadScopeVolumes(): Promise<void>;

  disk: DiskStateView | null;
  diskLoading: boolean;
  diskError: string | null;
  diskNode: DiskNodeResponse | null;
  diskNodeLoading: boolean;
  diskNodeError: string | null;
  diskSort: string;
  diskViewMode: "treemap" | "list";
  diskSelectedPath: string | null;
  diskScanning: boolean;
  diskRefreshing: boolean;
  scopeRefreshing: boolean;
  scopeRefreshError: string | null;
  scopeRefreshResult: IncrementalRefreshResult | null;

  loadDiskState(): Promise<void>;
  startDiskScan(root: string | null, scope?: ScanScope): Promise<void>;
  cancelDiskScan(): Promise<void>;
  loadDiskNode(nodeId: number | null, append?: boolean): Promise<void>;
  loadMoreDiskChildren(): Promise<void>;
  setDiskSort(sort: string): Promise<void>;
  setDiskViewMode(mode: "treemap" | "list"): void;
  setDiskSelectedPath(path: string | null): void;
  refreshDiskNode(nodeId: number, sort?: string): Promise<void>;
  cancelDiskRefresh(): Promise<void>;
  incrementalRefreshScope(): Promise<void>;
  cancelScopeIncrementalRefresh(): Promise<void>;

  large: LargeView | null;
  largeLoading: boolean;
  largeError: string | null;
  largeScanning: boolean;
  largeRoots: string[];
  largeQuery: LargeQuery;
  largeSelected: Set<string>;
  largeSelectedSizes: Map<string, number>;
  largeSelectedBytes: number;
  largeViewLoading: boolean;

  loadLargeView(query?: LargeQuery): Promise<void>;
  addLargeRoot(path: string): void;
  removeLargeRoot(path: string): void;
  clearLargeRoots(): void;
  startLargeScan(minSizeMb: number | null, scope?: ScanScope): Promise<void>;
  cancelLargeScan(): Promise<void>;
  setLargeQuery(patch: Partial<LargeQuery>): Promise<void>;
  toggleLarge(id: string, checked: boolean): void;
  selectAllLarge(): void;
  clearLargeSelection(): void;
  createLargePlan(): Promise<void>;
  addLargeExclusion(path: string): Promise<boolean>;

  dupes: DupesView | null;
  dupesLoading: boolean;
  dupesError: string | null;
  dupesScanning: boolean;
  dupesRoots: string[];
  dupesQuery: string;
  dupesOffset: number;
  dupesLimit: number;
  dupesKeep: Record<string, string>;
  dupesSelected: Set<string>;

  loadDupesView(offset?: number, query?: string): Promise<void>;
  refreshAfterMutation(): void;
  addDupesRoot(path: string): void;
  removeDupesRoot(path: string): void;
  clearDupesRoots(): void;
  startDupesScan(minSizeMb: number | null, scope?: ScanScope): Promise<void>;
  cancelDupesScan(): Promise<void>;
  setDupesQuery(query: string): void;
  setDupesKeep(groupId: string, path: string): void;
  toggleDupesCopy(groupId: string, path: string, checked: boolean): void;
  selectGroupRemovable(groupId: string): void;
  clearDupesSelection(): void;
  createDupesPlan(): Promise<void>;
}

let diskPollTimer: ReturnType<typeof setTimeout> | null = null;
let largePollTimer: ReturnType<typeof setTimeout> | null = null;
let dupesPollTimer: ReturnType<typeof setTimeout> | null = null;

function sumSizes(ids: Set<string>, sizes: Map<string, number>): number {
  let total = 0;
  for (const id of ids) total += sizes.get(id) ?? 0;
  return total;
}

function stopTimer(t: ReturnType<typeof setTimeout> | null) {
  if (t) clearTimeout(t);
}

export const useCleanupDisk = create<DiskState>((set, get) => ({
  scanScope: DEFAULT_SCOPE,
  scopeInfo: null,
  scopeVolumes: [],
  scopeLoaded: false,
  scopeLoading: false,
  scopeError: null,

  async loadScope() {
    if (get().scopeLoading) return;
    set({ scopeLoading: true, scopeError: null });
    try {
      const info = await cleanupR3Api.scopeGet();
      set({
        scanScope: info.scope,
        scopeInfo: info,
        scopeLoaded: true,
        scopeLoading: false,
      });
      // Load volume list in background (small, read-only mount table).
      void get().loadScopeVolumes();
    } catch (e) {
      set({
        scopeError: appErrorText(e),
        scopeLoaded: true,
        scopeLoading: false,
        scanScope: DEFAULT_SCOPE,
      });
    }
  },

  setScopeDraft(scope) {
    set({ scanScope: scope, scopeError: null });
  },

  async saveScope(scope) {
    set({ scopeLoading: true, scopeError: null });
    try {
      const info = await cleanupR3Api.scopeSet(scope);
      const prev = get();
      set({
        scanScope: info.scope,
        scopeInfo: info,
        scopeLoaded: true,
        scopeLoading: false,
        // Scope changed: loaded disk tree/large/dupes results belong to the
        // previous scope and must not stay usable as if they matched.
        disk: null,
        diskNode: null,
        diskSelectedPath: null,
        diskError: null,
        diskNodeError: null,
        scopeRefreshResult: null,
        scopeRefreshError: null,
        large: prev.large
          ? {
              ...prev.large,
              stale: true,
              job: { ...prev.large.job, stale: true },
            }
          : null,
        dupes: prev.dupes
          ? {
              ...prev.dupes,
              stale: true,
              job: { ...prev.dupes.job, stale: true },
            }
          : null,
        largeSelected: new Set<string>(),
        largeSelectedSizes: new Map<string, number>(),
        largeSelectedBytes: 0,
        dupesSelected: new Set<string>(),
      });
      return true;
    } catch (e) {
      set({ scopeError: appErrorText(e), scopeLoading: false });
      return false;
    }
  },

  async loadScopeVolumes() {
    try {
      const vols = await cleanupR3Api.scopeVolumes();
      set({ scopeVolumes: vols });
    } catch {
      // Volume list is auxiliary; resolution errors surface on scan/scope set.
    }
  },

  disk: null,
  diskLoading: false,
  diskError: null,
  diskNode: null,
  diskNodeLoading: false,
  diskNodeError: null,
  diskRefreshing: false,
  scopeRefreshing: false,
  scopeRefreshError: null,
  scopeRefreshResult: null,
  diskSort: "size",
  diskViewMode: "treemap",
  diskSelectedPath: null,
  diskScanning: false,

  async loadDiskState() {
    set({ diskLoading: true, diskError: null });
    try {
      const disk = await cleanupR3Api.diskState();
      set({ disk, diskLoading: false });
      if (disk.meta) {
        await get().loadDiskNode(null);
      }
    } catch (e) {
      set({ diskError: appErrorText(e), diskLoading: false });
    }
  },

  async startDiskScan(root, scope) {
    stopTimer(diskPollTimer);
    const chosen = scope ?? get().scanScope;
    set({
      diskError: null,
      diskScanning: true,
      diskNode: null,
      diskSelectedPath: null,
      scopeRefreshResult: null,
      scopeRefreshError: null,
    });
    try {
      await cleanupR3Api.diskScanStart(root, JSON.stringify(chosen));
      const poll = async () => {
        try {
          const state = await cleanupR3Api.diskState();
          set({ disk: state });
          if (state.job.state === "running") {
            diskPollTimer = setTimeout(() => void poll(), 150);
          } else {
            set({ diskScanning: false });
            if (state.meta) {
              await get().loadDiskNode(null);
            } else if (state.job.message) {
              set({ diskError: state.job.message });
            }
          }
        } catch (e) {
          set({ diskScanning: false, diskError: appErrorText(e) });
        }
      };
      diskPollTimer = setTimeout(() => void poll(), 100);
    } catch (e) {
      set({ diskScanning: false, diskError: appErrorText(e) });
    }
  },

  async cancelDiskScan() {
    try {
      await cleanupR3Api.diskScanCancel();
    } catch {
      // Polling observes the final state.
    }
  },

  async loadDiskNode(nodeId, append = false) {
    set({ diskNodeLoading: true, diskNodeError: null });
    try {
      const offset =
        append && get().diskNode ? get().diskNode!.view.children.length : 0;
      const res = await cleanupR3Api.diskNode(
        nodeId,
        offset,
        200,
        get().diskSort
      );
      if (
        append &&
        get().diskNode &&
        res.view.node.id === get().diskNode!.view.node.id
      ) {
        const prev = get().diskNode!;
        set({
          diskNode: {
            ...res,
            view: {
              ...res.view,
              children: [...prev.view.children, ...res.view.children],
            },
          },
          diskNodeLoading: false,
        });
      } else {
        set({ diskNode: res, diskNodeLoading: false, diskSelectedPath: null });
      }
      const disk = get().disk;
      if (disk) set({ disk: { ...disk, stale: res.stale } });
    } catch (e) {
      set({ diskNodeError: appErrorText(e), diskNodeLoading: false });
    }
  },

  async loadMoreDiskChildren() {
    const cur = get().diskNode;
    if (!cur) return;
    await get().loadDiskNode(cur.view.node.id, true);
  },

  async setDiskSort(sort) {
    set({ diskSort: sort });
    const cur = get().diskNode;
    await get().loadDiskNode(cur ? cur.view.node.id : null);
  },

  setDiskViewMode(mode) {
    set({ diskViewMode: mode });
  },

  setDiskSelectedPath(path) {
    set({ diskSelectedPath: path });
  },

  async refreshDiskNode(nodeId, sort) {
    if (get().diskRefreshing) return;
    set({
      diskRefreshing: true,
      diskNodeLoading: true,
      diskNodeError: null,
    });
    try {
      const res = await cleanupR3Api.diskRefresh(nodeId, sort ?? "size");
      set({ diskNode: res, diskNodeLoading: false, diskRefreshing: false });
      const disk = await cleanupR3Api.diskState().catch(() => null);
      if (disk) set({ disk });
    } catch (e) {
      set({
        diskNodeError: appErrorText(e),
        diskNodeLoading: false,
        diskRefreshing: false,
      });
      const disk = await cleanupR3Api.diskState().catch(() => null);
      if (disk) set({ disk });
    }
  },

  async cancelDiskRefresh() {
    try {
      await cleanupR3Api.diskRefreshCancel();
    } catch {
      // Backend observes the cancel flag and returns REFRESH_CANCELLED.
    }
  },

  async incrementalRefreshScope() {
    if (get().scopeRefreshing) return;
    set({
      scopeRefreshing: true,
      scopeRefreshError: null,
      scopeRefreshResult: null,
    });
    try {
      const res = await cleanupR3Api.scopeIncrementalRefresh();
      set({
        scopeRefreshing: false,
        scopeRefreshResult: res,
        scopeRefreshError: null,
      });
      const disk = await cleanupR3Api.diskState().catch(() => null);
      if (disk) set({ disk });
      if (get().large) await get().loadLargeView();
      if (get().dupes) await get().loadDupesView();
    } catch (e) {
      set({ scopeRefreshing: false, scopeRefreshError: appErrorText(e) });
    }
  },

  async cancelScopeIncrementalRefresh() {
    try {
      await cleanupR3Api.scopeIncrementalRefreshCancel();
    } catch {
      // Backend returns REFRESH_CANCELLED after the flag is observed.
    }
  },

  // ---------------- large files ----------------

  large: null,
  largeLoading: false,
  largeError: null,
  largeScanning: false,
  largeRoots: [],
  largeQuery: { sort: "size_desc", offset: 0, limit: 200 },
  largeSelected: new Set<string>(),
  largeSelectedSizes: new Map<string, number>(),
  largeSelectedBytes: 0,
  largeViewLoading: false,

  async loadLargeView(query) {
    const merged = { ...get().largeQuery, ...(query ?? {}) };
    set({ largeQuery: merged, largeLoading: true, largeError: null });
    try {
      const large = await cleanupR3Api.largeView(merged);
      // Selection ids persist across query refinements within the same scan;
      // plan creation re-validates every id against the full backend result.
      set({
        large,
        largeLoading: false,
      });
    } catch (e) {
      set({ largeError: appErrorText(e), largeLoading: false });
    }
  },

  addLargeRoot(path) {
    const roots = get().largeRoots;
    if (!roots.includes(path)) set({ largeRoots: [...roots, path] });
  },

  removeLargeRoot(path) {
    set({ largeRoots: get().largeRoots.filter((r) => r !== path) });
  },

  clearLargeRoots() {
    set({ largeRoots: [] });
  },

  async startLargeScan(minSizeMb, scope) {
    stopTimer(largePollTimer);
    const chosen = scope ?? get().scanScope;
    set({
      largeError: null,
      largeScanning: true,
      largeSelected: new Set(),
      largeSelectedBytes: 0,
    });
    try {
      await cleanupR3Api.largeScanStart([], minSizeMb, JSON.stringify(chosen));
      const poll = async () => {
        try {
          const status = await cleanupR3Api.largeStatus();
          if (status.state === "running") {
            const cur = get().large;
            if (cur) set({ large: { ...cur, job: status } });
            largePollTimer = setTimeout(() => void poll(), 150);
          } else {
            set({ largeScanning: false });
            if (status.state === "failed" && status.message) {
              set({ largeError: status.message });
            }
            await get().loadLargeView({ offset: 0 });
          }
        } catch (e) {
          set({ largeScanning: false, largeError: appErrorText(e) });
        }
      };
      largePollTimer = setTimeout(() => void poll(), 100);
    } catch (e) {
      set({ largeScanning: false, largeError: appErrorText(e) });
    }
  },

  async cancelLargeScan() {
    try {
      await cleanupR3Api.largeCancel();
    } catch {
      // polling observes the final state
    }
  },

  async setLargeQuery(patch) {
    await get().loadLargeView(patch);
  },

  toggleLarge(id, checked) {
    const view = get().large;
    if (!view) return;
    const file = view.query.items.find((f) => f.id === id);
    if (!file || !file.selectable || file.protected) return;
    const next = new Set(get().largeSelected);
    const sizes = new Map(get().largeSelectedSizes);
    if (checked) {
      next.add(id);
      sizes.set(id, file.sizeBytes);
    } else {
      next.delete(id);
      sizes.delete(id);
    }
    set({
      largeSelected: next,
      largeSelectedSizes: sizes,
      largeSelectedBytes: sumSizes(next, sizes),
    });
  },

  selectAllLarge() {
    const view = get().large;
    if (!view) return;
    const next = new Set(get().largeSelected);
    const sizes = new Map(get().largeSelectedSizes);
    for (const f of view.query.items) {
      if (f.selectable && !f.protected) {
        next.add(f.id);
        sizes.set(f.id, f.sizeBytes);
      }
    }
    set({
      largeSelected: next,
      largeSelectedSizes: sizes,
      largeSelectedBytes: sumSizes(next, sizes),
    });
  },

  clearLargeSelection() {
    set({
      largeSelected: new Set<string>(),
      largeSelectedSizes: new Map<string, number>(),
      largeSelectedBytes: 0,
    });
  },

  async createLargePlan() {
    const ids = [...get().largeSelected];
    if (ids.length === 0) return;
    set({ largeLoading: true, largeError: null });
    try {
      const plan = await cleanupR3Api.largePlanCreate(ids);
      set({
        largeLoading: false,
        largeSelected: new Set(),
        largeSelectedSizes: new Map<string, number>(),
        largeSelectedBytes: 0,
      });
      useCleanupR3.getState().setFilePlan(plan);
    } catch (e) {
      set({ largeError: appErrorText(e), largeLoading: false });
    }
  },

  async addLargeExclusion(path) {
    try {
      await cleanupR3Api.largeAddExclusion(path);
      await get().loadLargeView();
      return true;
    } catch (e) {
      set({ largeError: appErrorText(e) });
      return false;
    }
  },

  // ---------------- duplicates ----------------

  dupes: null,
  dupesLoading: false,
  dupesError: null,
  dupesScanning: false,
  dupesRoots: [],
  dupesQuery: "",
  dupesOffset: 0,
  dupesLimit: 20,
  dupesKeep: {},
  dupesSelected: new Set<string>(),

  async loadDupesView(offset, query) {
    const off = offset ?? get().dupesOffset;
    const q = query ?? get().dupesQuery;
    set({
      dupesLoading: true,
      dupesError: null,
      dupesOffset: off,
      dupesQuery: q,
    });
    try {
      const dupes = await cleanupR3Api.dupesView(off, get().dupesLimit, q);
      // Selections are scoped to the loaded page so totals shown to the user
      // are always derived from data actually on screen.
      const validKeys = new Set<string>();
      const validGroups = new Set<string>();
      for (const g of dupes.groups) {
        validGroups.add(g.id);
        for (const c of g.copies) validKeys.add(`${g.id}:${c.path}`);
      }
      const nextSel = new Set<string>();
      for (const key of get().dupesSelected)
        if (validKeys.has(key)) nextSel.add(key);
      const nextKeep: Record<string, string> = {};
      for (const [gid, kp] of Object.entries(get().dupesKeep)) {
        if (validGroups.has(gid)) nextKeep[gid] = kp;
      }
      set({
        dupes,
        dupesLoading: false,
        dupesSelected: nextSel,
        dupesKeep: nextKeep,
      });
    } catch (e) {
      set({ dupesError: appErrorText(e), dupesLoading: false });
    }
  },

  addDupesRoot(path) {
    const roots = get().dupesRoots;
    if (!roots.includes(path)) set({ dupesRoots: [...roots, path] });
  },

  removeDupesRoot(path) {
    set({ dupesRoots: get().dupesRoots.filter((r) => r !== path) });
  },

  clearDupesRoots() {
    set({ dupesRoots: [] });
  },

  async startDupesScan(minSizeMb, scope) {
    stopTimer(dupesPollTimer);
    const chosen = scope ?? get().scanScope;
    set({
      dupesError: null,
      dupesScanning: true,
      dupesSelected: new Set(),
      dupesKeep: {},
      dupesOffset: 0,
    });
    try {
      await cleanupR3Api.dupesScanStart([], minSizeMb, JSON.stringify(chosen));
      const poll = async () => {
        try {
          const status = await cleanupR3Api.dupesStatus();
          if (status.state === "running") {
            const cur = get().dupes;
            if (cur) set({ dupes: { ...cur, job: status } });
            dupesPollTimer = setTimeout(() => void poll(), 150);
          } else {
            set({ dupesScanning: false });
            if (status.state === "failed" && status.message) {
              set({ dupesError: status.message });
            }
            await get().loadDupesView(0);
          }
        } catch (e) {
          set({ dupesScanning: false, dupesError: appErrorText(e) });
        }
      };
      dupesPollTimer = setTimeout(() => void poll(), 100);
    } catch (e) {
      set({ dupesScanning: false, dupesError: appErrorText(e) });
    }
  },

  async cancelDupesScan() {
    try {
      await cleanupR3Api.dupesCancel();
    } catch {
      // polling observes the final state
    }
  },

  setDupesQuery(query) {
    void get().loadDupesView(0, query);
  },

  setDupesKeep(groupId, path) {
    const dupes = get().dupes;
    const selected = new Set(get().dupesSelected);
    if (dupes) {
      for (const g of dupes.groups) {
        if (g.id !== groupId) continue;
        for (const c of g.copies) {
          if (c.path === path) selected.delete(`${g.id}:${c.path}`);
        }
      }
    }
    set({
      dupesKeep: { ...get().dupesKeep, [groupId]: path },
      dupesSelected: selected,
    });
  },

  toggleDupesCopy(groupId, path, checked) {
    const dupes = get().dupes;
    if (!dupes) return;
    const group = dupes.groups.find((g) => g.id === groupId);
    if (!group) return;
    const copy = group.copies.find((c) => c.path === path);
    if (!copy || !copy.selectable) return;
    const keep =
      get().dupesKeep[groupId] ?? group.copies[group.keepIndex]?.path ?? "";
    if (checked && path === keep) return; // keep copy can never be removed
    const key = `${groupId}:${path}`;
    const next = new Set(get().dupesSelected);
    if (checked) next.add(key);
    else next.delete(key);
    set({ dupesSelected: next });
  },

  selectGroupRemovable(groupId) {
    const dupes = get().dupes;
    if (!dupes) return;
    const group = dupes.groups.find((g) => g.id === groupId);
    if (!group) return;
    const keep =
      get().dupesKeep[groupId] ?? group.copies[group.keepIndex]?.path ?? "";
    const next = new Set(get().dupesSelected);
    for (const c of group.copies) {
      if (c.path !== keep && c.selectable) next.add(`${groupId}:${c.path}`);
    }
    set({ dupesSelected: next });
  },

  clearDupesSelection() {
    set({ dupesSelected: new Set<string>() });
  },

  async createDupesPlan() {
    const dupes = get().dupes;
    if (!dupes) return;
    const byGroup = new Map<string, string[]>();
    for (const key of get().dupesSelected) {
      const idx = key.indexOf(":");
      if (idx <= 0) continue;
      const groupId = key.slice(0, idx);
      const path = key.slice(idx + 1);
      const arr = byGroup.get(groupId) ?? [];
      arr.push(path);
      byGroup.set(groupId, arr);
    }
    const removals: DupRemovalRequest[] = [];
    for (const [groupId, paths] of byGroup) {
      const group = dupes.groups.find((g) => g.id === groupId);
      if (!group) continue;
      const keep =
        get().dupesKeep[groupId] ??
        group.copies[group.keepIndex]?.path ??
        group.copies[0]?.path;
      if (!keep) continue;
      const filtered = paths.filter((p) => p !== keep);
      if (filtered.length === 0) continue;
      removals.push({ groupId, keepPath: keep, removePaths: filtered });
    }
    if (removals.length === 0) return;
    set({ dupesLoading: true, dupesError: null });
    try {
      const plan = await cleanupR3Api.dupesPlanCreate(removals);
      set({
        dupesLoading: false,
        dupesSelected: new Set(),
        dupesKeep: {},
      });
      useCleanupR3.getState().setFilePlan(plan);
    } catch (e) {
      set({ dupesError: appErrorText(e), dupesLoading: false });
    }
  },

  refreshAfterMutation() {
    // Refresh any loaded R5 views so stale banners, disabled plan buttons and
    // occupancy counters reflect files changed by a file plan (including the
    // ones executed from other cleanup pages).
    const s = get();
    if (s.large) void get().loadLargeView();
    if (s.dupes) void get().loadDupesView(0);
    if (s.disk) void get().loadDiskState();
  },
}));
