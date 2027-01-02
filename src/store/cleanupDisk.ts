import { create } from "zustand";
import { appErrorText, cleanupR3Api } from "@/lib/cleanupR3Api";
import { globalPlanCreate } from "@/lib/cleanupUnifiedApi";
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
  setLargeSelection(ids: string[], checked: boolean): void;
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
  dupesSelectedSizes: Map<string, number>;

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

// Response attribution guards: an older async response must never overwrite a
// newer one (A -> B -> B returns -> A returns must keep B).
let diskStateSeq = 0;
let diskNodeSeq = 0;
let largeViewSeq = 0;
let dupesViewSeq = 0;
let diskPollToken = 0;
let largePollToken = 0;
let dupesPollToken = 0;
let largeIdentity = "";
let dupesIdentity = "";

function largeViewIdentity(view: LargeView): string {
  return `${view.scannedAtMs ?? 0}:${view.generation}:${view.totalFound}`;
}

function dupesViewIdentity(view: DupesView): string {
  return `${view.scannedAtMs ?? 0}:${view.generation}`;
}

function sumSizes(ids: Set<string>, sizes: Map<string, number>): number {
  let total = 0;
  for (const id of ids) total += sizes.get(id) ?? 0;
  return total;
}

function stopTimer(t: ReturnType<typeof setTimeout> | null) {
  if (t) clearTimeout(t);
}

// Matches muxlayer_cleanup::util::fnv1a_hex(&[path]) used for dupes candidate ids.
function fnv1aHexUtf8(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let hash = 0xcbf29ce484222325n;
  const prime = 0x100000001b3n;
  const mask = 0xffffffffffffffffn;
  for (const b of bytes) {
    hash ^= BigInt(b);
    hash = (hash * prime) & mask;
  }
  return hash.toString(16).padStart(16, "0");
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
    dupesIdentity = "";
    largeIdentity = "";
    set({
      scopeLoading: true,
      scopeError: null,
      dupesKeep: {},
      dupesSelected: new Set<string>(),
      dupesSelectedSizes: new Map<string, number>(),
    });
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
    const seq = ++diskStateSeq;
    set({ diskLoading: true, diskError: null });
    try {
      const disk = await cleanupR3Api.diskState();
      if (seq !== diskStateSeq) return;
      set({ disk, diskLoading: false });
      if (disk.meta) {
        await get().loadDiskNode(null);
      }
    } catch (e) {
      if (seq !== diskStateSeq) return;
      set({ diskError: appErrorText(e), diskLoading: false });
    }
  },

  async startDiskScan(root, scope) {
    stopTimer(diskPollTimer);
    const token = ++diskPollToken;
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
        if (token !== diskPollToken) return;
        try {
          const state = await cleanupR3Api.diskState();
          if (token !== diskPollToken) return;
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
          if (token !== diskPollToken) return;
          set({ diskScanning: false, diskError: appErrorText(e) });
        }
      };
      diskPollTimer = setTimeout(() => void poll(), 100);
    } catch (e) {
      if (token !== diskPollToken) return;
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
    const seq = ++diskNodeSeq;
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
      if (seq !== diskNodeSeq) return;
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
      if (seq !== diskNodeSeq) return;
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
    const seq = ++largeViewSeq;
    const merged = { ...get().largeQuery, ...(query ?? {}) };
    set({ largeQuery: merged, largeLoading: true, largeError: null });
    try {
      const large = await cleanupR3Api.largeView(merged);
      if (seq !== largeViewSeq) return;
      const identity = largeViewIdentity(large);
      const newScan = identity !== largeIdentity && large.loaded;
      if (newScan) largeIdentity = identity;
      // Selection ids persist across query refinements and pages within the
      // same scan; a new scan resets them.
      set({
        large,
        largeLoading: false,
        ...(newScan
          ? {
              largeSelected: new Set<string>(),
              largeSelectedSizes: new Map<string, number>(),
              largeSelectedBytes: 0,
            }
          : {}),
      });
    } catch (e) {
      if (seq !== largeViewSeq) return;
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
    const token = ++largePollToken;
    largeIdentity = "";
    const chosen = scope ?? get().scanScope;
    set({
      largeError: null,
      largeScanning: true,
      largeSelected: new Set<string>(),
      largeSelectedSizes: new Map<string, number>(),
      largeSelectedBytes: 0,
    });
    try {
      await cleanupR3Api.largeScanStart([], minSizeMb, JSON.stringify(chosen));
      const poll = async () => {
        if (token !== largePollToken) return;
        try {
          const status = await cleanupR3Api.largeStatus();
          if (token !== largePollToken) return;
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
          if (token !== largePollToken) return;
          set({ largeScanning: false, largeError: appErrorText(e) });
        }
      };
      largePollTimer = setTimeout(() => void poll(), 100);
    } catch (e) {
      if (token !== largePollToken) return;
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

  setLargeSelection(ids, checked) {
    const view = get().large;
    if (!view) return;
    const byId = new Map(view.query.items.map((f) => [f.id, f]));
    const next = new Set(get().largeSelected);
    const sizes = new Map(get().largeSelectedSizes);
    for (const id of ids) {
      const file = byId.get(id);
      if (!file || !file.selectable || file.protected) continue;
      if (checked) {
        next.add(id);
        sizes.set(id, file.sizeBytes);
      } else {
        next.delete(id);
        sizes.delete(id);
      }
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
    get().setLargeSelection(
      view.query.items
        .filter((f) => f.selectable && !f.protected)
        .map((f) => f.id),
      true
    );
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
      // Unified global candidate plan: enforces protections and cross-module
      // de-duplication for legacy module entry points too.
      const plan = await globalPlanCreate(ids.map((id) => `large:${id}`));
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
  dupesSelectedSizes: new Map<string, number>(),

  async loadDupesView(offset, query) {
    const seq = ++dupesViewSeq;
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
      if (seq !== dupesViewSeq) return;
      const identity = dupesViewIdentity(dupes);
      const newScan = identity !== dupesIdentity && dupes.loaded;
      if (newScan) dupesIdentity = identity;
      // Keep selections across pages/filters within one scan. Seed the default
      // keep path for every loaded group so plans built from hidden pages
      // always reference a real kept copy.
      const nextKeep: Record<string, string> = newScan
        ? {}
        : { ...get().dupesKeep };
      for (const g of dupes.groups) {
        if (!nextKeep[g.id]) {
          const def = g.copies[g.keepIndex]?.path ?? g.copies[0]?.path;
          if (def) nextKeep[g.id] = def;
        }
      }
      if (newScan) {
        set({
          dupes,
          dupesLoading: false,
          dupesKeep: nextKeep,
          dupesSelected: new Set<string>(),
          dupesSelectedSizes: new Map<string, number>(),
        });
      } else {
        // Drop selections for a copy that was just set as the kept copy.
        const nextSel = new Set<string>();
        const sizes = new Map<string, number>();
        const oldSizes = get().dupesSelectedSizes;
        for (const key of get().dupesSelected) {
          const idx = key.indexOf(":");
          const gid = key.slice(0, idx);
          const path = key.slice(idx + 1);
          if (idx > 0 && nextKeep[gid] === path) continue;
          nextSel.add(key);
          if (oldSizes.has(key)) sizes.set(key, oldSizes.get(key) as number);
        }
        set({
          dupes,
          dupesLoading: false,
          dupesKeep: nextKeep,
          dupesSelected: nextSel,
          dupesSelectedSizes: sizes,
        });
      }
    } catch (e) {
      if (seq !== dupesViewSeq) return;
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
    const token = ++dupesPollToken;
    dupesIdentity = "";
    const chosen = scope ?? get().scanScope;
    set({
      dupesError: null,
      dupesScanning: true,
      dupesSelected: new Set(),
      dupesSelectedSizes: new Map<string, number>(),
      dupesKeep: {},
      dupesOffset: 0,
    });
    try {
      await cleanupR3Api.dupesScanStart([], minSizeMb, JSON.stringify(chosen));
      const poll = async () => {
        if (token !== dupesPollToken) return;
        try {
          const status = await cleanupR3Api.dupesStatus();
          if (token !== dupesPollToken) return;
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
          if (token !== dupesPollToken) return;
          set({ dupesScanning: false, dupesError: appErrorText(e) });
        }
      };
      dupesPollTimer = setTimeout(() => void poll(), 100);
    } catch (e) {
      if (token !== dupesPollToken) return;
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
    const key = `${groupId}:${path}`;
    const selected = new Set(get().dupesSelected);
    selected.delete(key);
    const sizes = new Map(get().dupesSelectedSizes);
    sizes.delete(key);
    set({
      dupesKeep: { ...get().dupesKeep, [groupId]: path },
      dupesSelected: selected,
      dupesSelectedSizes: sizes,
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
    const sizes = new Map(get().dupesSelectedSizes);
    if (checked) {
      next.add(key);
      sizes.set(key, copy.allocatedBytes);
    } else {
      next.delete(key);
      sizes.delete(key);
    }
    set({ dupesSelected: next, dupesSelectedSizes: sizes });
  },

  selectGroupRemovable(groupId) {
    const dupes = get().dupes;
    if (!dupes) return;
    const group = dupes.groups.find((g) => g.id === groupId);
    if (!group) return;
    const keep =
      get().dupesKeep[groupId] ?? group.copies[group.keepIndex]?.path ?? "";
    const next = new Set(get().dupesSelected);
    const sizes = new Map(get().dupesSelectedSizes);
    for (const c of group.copies) {
      if (c.path !== keep && c.selectable) {
        next.add(`${groupId}:${c.path}`);
        sizes.set(`${groupId}:${c.path}`, c.allocatedBytes);
      }
    }
    set({ dupesSelected: next, dupesSelectedSizes: sizes });
  },

  clearDupesSelection() {
    set({
      dupesSelected: new Set<string>(),
      dupesSelectedSizes: new Map<string, number>(),
    });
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
      // Keep path is persisted per group even when the group is on another page.
      const keep = get().dupesKeep[groupId];
      if (!keep) continue;
      const filtered = paths.filter((p) => p !== keep);
      if (filtered.length === 0) continue;
      removals.push({ groupId, keepPath: keep, removePaths: filtered });
    }
    if (removals.length === 0) return;
    const aliasIds = [...get().dupesSelected]
      .map((key) => {
        const idx = key.indexOf(":");
        if (idx <= 0) return null;
        const groupId = key.slice(0, idx);
        const path = key.slice(idx + 1);
        const keep = get().dupesKeep[groupId];
        if (!keep || path === keep) return null;
        return `dupes:${groupId}:${fnv1aHexUtf8(path)}`;
      })
      .filter((id): id is string => id !== null);
    if (aliasIds.length === 0) return;
    set({ dupesLoading: true, dupesError: null });
    try {
      const plan = await globalPlanCreate(aliasIds);
      set({
        dupesLoading: false,
        dupesSelected: new Set(),
        dupesSelectedSizes: new Map<string, number>(),
      });
      useCleanupR3.getState().setFilePlan(plan);
    } catch (e) {
      set({ dupesError: appErrorText(e), dupesLoading: false });
    }
  },

  refreshAfterMutation() {
    // Refresh any loaded R5 views so stale banners, disabled plan buttons and
    // occupancy counters reflect files changed by a file plan (including the
    // ones executed from other cleanup pages). Selections are dropped because
    // the file identities may have changed.
    const s = get();
    dupesIdentity = "";
    largeIdentity = "";
    if (s.large) {
      set({
        largeSelected: new Set<string>(),
        largeSelectedSizes: new Map<string, number>(),
        largeSelectedBytes: 0,
      });
      void get().loadLargeView({ offset: 0 });
    }
    if (s.dupes) {
      set({
        dupesSelected: new Set<string>(),
        dupesSelectedSizes: new Map<string, number>(),
        dupesKeep: {},
      });
      void get().loadDupesView(0);
    }
    if (s.disk) void get().loadDiskState();
  },
}));
