import { beforeEach, describe, expect, it, vi } from "vitest";
import { cleanupR3Api } from "@/lib/cleanupR3Api";
import { useCleanupR3 } from "./cleanupR3";
import type {
  AppInfo,
  AssociationItem,
  AssociationScan,
} from "@/types/cleanupR3";

vi.mock("@/lib/cleanupR3Api", () => ({
  cleanupR3Api: {
    appsAssociations: vi.fn(),
    quarantineRestore: vi.fn(),
    quarantineList: vi.fn(),
  },
  appErrorCode: (e: unknown) =>
    e && typeof e === "object" && "code" in e
      ? String((e as { code: unknown }).code)
      : "UNKNOWN",
  appErrorText: (e: unknown) =>
    e && typeof e === "object" && "message" in e
      ? String((e as { message: unknown }).message)
      : String(e),
}));

function app(over: Partial<AppInfo> = {}): AppInfo {
  return {
    id: "app1",
    name: "Alpha",
    bundleId: "com.test.alpha",
    version: "1.0",
    buildVersion: null,
    path: "/Applications/Alpha.app",
    bundleDir: "/Applications",
    isSystem: false,
    isSelf: false,
    isRunning: false,
    runningKnown: true,
    size: {
      allocatedBytes: 1024,
      logicalBytes: 1024,
      files: 1,
      sizeKnown: true,
    },
    signed: null,
    teamId: null,
    signer: null,
    source: "manual",
    sourceDetail: null,
    lastUsedMs: null,
    officialUninstall: false,
    officialReasons: [],
    incompleteBundle: false,
    hasMasReceipt: false,
    sensitive: false,
    protected: false,
    protectedReason: null,
    blockedReasons: [],
    uninstallable: true,
    batchEligible: true,
    sameBundleCopies: [],
    ...over,
  } as AppInfo;
}

function item(
  id: string,
  over: Partial<AssociationItem> = {}
): AssociationItem {
  return {
    id,
    label: id,
    category: "cache",
    path: `/Library/Caches/${id}`,
    evidence: "exact_bundle_id",
    reason: "r",
    selectable: true,
    defaultSelectedDeep: true,
    protected: false,
    shared: false,
    systemLevel: false,
    accessible: true,
    sizeKnown: true,
    allocatedBytes: 100,
    logicalBytes: 100,
    files: 1,
    notes: [],
    ...over,
  } as AssociationItem;
}

function scan(over: Partial<AssociationScan> = {}): AssociationScan {
  return {
    appRunning: false,
    runningKnown: true,
    items: [
      item("cache"),
      item("prefs", { defaultSelectedDeep: false }),
      item("heuristic", {
        selectable: false,
        defaultSelectedDeep: false,
        evidence: "heuristic",
      }),
    ],
    warnings: [],
    groupClaimsComplete: true,
    ...over,
  } as AssociationScan;
}

describe("cleanupR3 app uninstall selection", () => {
  beforeEach(() => {
    vi.mocked(cleanupR3Api.quarantineRestore).mockReset();
    vi.mocked(cleanupR3Api.quarantineList).mockReset();
    useCleanupR3.setState({
      apps: {
        apps: [app()],
        loaded: true,
        stale: false,
        runningKnown: true,
        errors: [],
        loadedAtMs: 0,
      } as never,
      assoc: null,
      assocAppId: null,
      assocSelected: new Set<string>(),
      bundleSelected: false,
      appMode: "normal",
    });
    vi.mocked(cleanupR3Api.appsAssociations).mockReset();
  });

  it("keeps the restore failure reason after refreshing the quarantine list", async () => {
    vi.mocked(cleanupR3Api.quarantineRestore).mockRejectedValue({
      code: "RESTORE_CONFLICT",
      message: "原位置已存在同名文件或目录",
    });
    vi.mocked(cleanupR3Api.quarantineList).mockResolvedValue({
      entries: [],
      activeBytes: 0,
      activeCount: 0,
      count: 0,
      autoPurgeDays: 0,
    } as never);
    const ok = await useCleanupR3.getState().restoreQuarantine("entry-1");
    expect(ok).toBe(false);
    expect(useCleanupR3.getState().quarantineError).toBe(
      "原位置已存在同名文件或目录"
    );
    expect(useCleanupR3.getState().restoringId).toBeNull();
  });

  it("preselects only the bundle in normal mode when a runnable app is opened", async () => {
    vi.mocked(cleanupR3Api.appsAssociations).mockResolvedValue({
      app: app(),
      scan: scan(),
    } as never);
    await useCleanupR3.getState().openApp("app1");
    const s = useCleanupR3.getState();
    expect(s.appMode).toBe("normal");
    expect(s.bundleSelected).toBe(true);
    expect(s.assocSelected.size).toBe(0);
  });

  it("deep mode preselects bundle and deep-default related items", async () => {
    vi.mocked(cleanupR3Api.appsAssociations).mockResolvedValue({
      app: app(),
      scan: scan(),
    } as never);
    await useCleanupR3.getState().openApp("app1");
    useCleanupR3.getState().setAppMode("deep");
    const s = useCleanupR3.getState();
    expect(s.bundleSelected).toBe(true);
    expect([...s.assocSelected]).toEqual(["cache"]);
  });

  it("never preselects the bundle when it is blocked", async () => {
    vi.mocked(cleanupR3Api.appsAssociations).mockResolvedValue({
      app: app({ officialUninstall: true, officialReasons: ["launch_daemon"] }),
      scan: scan(),
    } as never);
    await useCleanupR3.getState().openApp("app1");
    expect(useCleanupR3.getState().bundleSelected).toBe(false);
    useCleanupR3.getState().setAppMode("deep");
    expect(useCleanupR3.getState().bundleSelected).toBe(false);
    expect([...useCleanupR3.getState().assocSelected]).toEqual(["cache"]);
  });
});
