import { useEffect, useMemo, useRef } from "react";
import { NavLink, Outlet, useLocation, useNavigate } from "react-router-dom";
import {
  AppWindow,
  Brush,
  Clock,
  Copy,
  FileSearch,
  FolderSearch,
  HardDrive,
  LayoutDashboard,
  Rocket,
  Settings as SettingsIcon,
  ShieldAlert,
  Sparkles,
  Trash2,
} from "lucide-react";
import { events } from "@/lib/bindings";
import { useI18n } from "@/lib/i18n";
import { useCleanup } from "@/store/cleanup";
import { useCleanupR3 } from "@/store/cleanupR3";
import { useCleanupDisk } from "@/store/cleanupDisk";
import { useCleanupScan } from "@/store/cleanupScan";
import { PlanDialog } from "@/components/cleanup/PlanDialog";
import { FilePlanDialog } from "@/components/cleanup/FilePlanDialog";
import { RecommendedDialog } from "@/components/cleanup/RecommendedDialog";
import { cn } from "@/lib/utils";

interface ScanProgressPayload {
  scan_id: string;
  generation: number;
  phase: string;
  entries_scanned: number;
  projects_found: number;
  candidates_found: number;
  permission_denied: number;
  errors_total: number;
  elapsed_ms: number;
}

interface ScanFinishedPayload {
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
}

interface PlanProgressPayload {
  plan_id: string;
  done_items: number;
  total_items: number;
  completed_items: number;
  skipped_items: number;
  failed_items: number;
  freed_bytes: number;
  current_project: string | null;
  current_path: string | null;
}

interface PlanFinishedPayload {
  plan_id: string;
}

type GroupId = "clean" | "apps" | "disk" | "manage";

const SUB_LINKS: {
  group: GroupId;
  to: string;
  labelKey: string;
  icon: typeof Brush;
  also?: string[];
}[] = [
  {
    group: "clean",
    to: "/cleanup",
    labelKey: "cleanup.tab.overview",
    icon: LayoutDashboard,
  },
  {
    group: "clean",
    to: "/cleanup/smart",
    labelKey: "cleanup.tab.smart",
    icon: Sparkles,
  },
  {
    group: "clean",
    to: "/cleanup/global",
    labelKey: "cleanup.tab.global",
    icon: LayoutDashboard,
  },
  {
    group: "clean",
    to: "/cleanup/dev",
    labelKey: "cleanup.tab.dev",
    icon: Brush,
    also: ["/cleanup/dev/"],
  },
  {
    group: "apps",
    to: "/cleanup/apps",
    labelKey: "cleanup.tab.apps",
    icon: AppWindow,
  },
  {
    group: "apps",
    to: "/cleanup/leftovers",
    labelKey: "cleanup.tab.leftovers",
    icon: Trash2,
  },
  {
    group: "apps",
    to: "/cleanup/startup",
    labelKey: "cleanup.tab.startup",
    icon: Rocket,
  },
  {
    group: "disk",
    to: "/cleanup/disk",
    labelKey: "cleanup.tab.diskAnalysis",
    icon: FolderSearch,
    also: ["/cleanup/disk-basic"],
  },
  {
    group: "disk",
    to: "/cleanup/large",
    labelKey: "cleanup.tab.large",
    icon: FileSearch,
  },
  {
    group: "disk",
    to: "/cleanup/duplicates",
    labelKey: "cleanup.tab.dupes",
    icon: Copy,
  },
  {
    group: "manage",
    to: "/cleanup/history",
    labelKey: "cleanup.tab.history",
    icon: Clock,
  },
  {
    group: "manage",
    to: "/cleanup/quarantine",
    labelKey: "cleanup.tab.quarantine",
    icon: ShieldAlert,
  },
  {
    group: "manage",
    to: "/cleanup/settings",
    labelKey: "cleanup.tab.settings",
    icon: SettingsIcon,
  },
];

const LAST_SUB_KEY = "muxlayer.cleanup.lastSub";

function loadLastSub(): Partial<Record<GroupId, string>> {
  try {
    const raw = localStorage.getItem(LAST_SUB_KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object") return {};
    return parsed as Partial<Record<GroupId, string>>;
  } catch {
    return {};
  }
}

function groupForPath(pathname: string): GroupId {
  if (
    pathname.startsWith("/cleanup/apps") ||
    pathname.startsWith("/cleanup/leftovers") ||
    pathname.startsWith("/cleanup/startup")
  ) {
    return "apps";
  }
  if (
    pathname.startsWith("/cleanup/disk") ||
    pathname.startsWith("/cleanup/large") ||
    pathname.startsWith("/cleanup/duplicates")
  ) {
    return "disk";
  }
  if (
    pathname.startsWith("/cleanup/history") ||
    pathname.startsWith("/cleanup/quarantine") ||
    pathname.startsWith("/cleanup/settings")
  ) {
    return "manage";
  }
  return "clean";
}

function isSubActive(to: string, also: string[] | undefined, p: string) {
  if (to === "/cleanup") return p === "/cleanup" || p === "/cleanup/";
  if (to === "/cleanup/dev")
    return p === "/cleanup/dev" || p.startsWith("/cleanup/dev/");
  return p === to || (also ?? []).some((a) => p.startsWith(a));
}

export function CleanupLayout() {
  const { t } = useI18n();
  const location = useLocation();
  const navigate = useNavigate();
  const activeGroup = groupForPath(location.pathname);
  const fullScanState = useCleanupScan((s) => s.state);
  const lastSubRef = useRef<Partial<Record<GroupId, string>>>(loadLastSub());

  useEffect(() => {
    void useCleanup.getState().init();
    void useCleanupDisk.getState().loadScope();
  }, []);

  // Selection is scoped to a page; route changes never carry it across views.
  useEffect(() => {
    useCleanup.getState().clearSelection();
  }, [location.pathname]);

  // Remember the last visited subpage of each primary group.
  useEffect(() => {
    const match = SUB_LINKS.find((l) =>
      isSubActive(l.to, l.also, location.pathname)
    );
    if (!match) return;
    if (lastSubRef.current[match.group] === match.to) return;
    lastSubRef.current = { ...lastSubRef.current, [match.group]: match.to };
    try {
      localStorage.setItem(LAST_SUB_KEY, JSON.stringify(lastSubRef.current));
    } catch {
      // Remembering navigation is a convenience; ignore storage failures.
    }
  }, [location.pathname]);

  useEffect(() => {
    const listeners = [
      events.cleanupScanProgress.listen((event) => {
        useCleanup
          .getState()
          .handleScanProgress(event.payload as unknown as ScanProgressPayload);
      }),
      events.cleanupIndexUpdated.listen(() => {
        // Background index refresh: refresh derived views (debounced) unless a
        // unified scan is running (it drives its own progressive refresh).
        if (useCleanupScan.getState().state === "running") return;
        const any = globalThis as unknown as {
          __muxlayerIndexRefresh?: ReturnType<typeof setTimeout>;
        };
        if (any.__muxlayerIndexRefresh) clearTimeout(any.__muxlayerIndexRefresh);
        any.__muxlayerIndexRefresh = setTimeout(() => {
          void Promise.allSettled([
            useCleanupDisk.getState().loadDiskState(),
            useCleanupDisk.getState().loadLargeView({ offset: 0 }),
            useCleanupDisk.getState().loadDupesView(0),
            useCleanupDisk.getState().loadScope(),
            useCleanupR3.getState().loadOverview(),
            useCleanupR3.getState().loadSmartView(),
          ]);
        }, 400);
      }),
      events.cleanupScanFinished.listen((event) => {
        void useCleanup
          .getState()
          .handleScanFinished(event.payload as unknown as ScanFinishedPayload);
      }),
      events.cleanupPlanProgress.listen((event) => {
        useCleanup
          .getState()
          .handlePlanProgress(event.payload as unknown as PlanProgressPayload);
      }),
      events.cleanupPlanFinished.listen((event) => {
        const payload = event.payload as unknown as PlanFinishedPayload;
        void useCleanup.getState().pollPlanResult(payload.plan_id);
      }),
    ];
    return () => {
      for (const listener of listeners) {
        void listener.then((stop) => stop()).catch(() => undefined);
      }
    };
  }, []);

  const groups: {
    id: GroupId;
    to: string;
    label: string;
    icon: typeof Brush;
  }[] = useMemo(
    () => [
      {
        id: "clean",
        to: "/cleanup",
        label: t("cleanup.tab.group.clean"),
        icon: Brush,
      },
      {
        id: "apps",
        to: "/cleanup/apps",
        label: t("cleanup.tab.group.apps"),
        icon: AppWindow,
      },
      {
        id: "disk",
        to: "/cleanup/disk",
        label: t("cleanup.tab.group.disk"),
        icon: HardDrive,
      },
      {
        id: "manage",
        to: "/cleanup/history",
        label: t("cleanup.tab.group.manage"),
        icon: ShieldAlert,
      },
    ],
    [t]
  );

  const groupTarget = (g: (typeof groups)[number]) =>
    lastSubRef.current[g.id] ?? g.to;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex-none border-b border-border">
        <div className="mx-auto w-full max-w-[1260px] px-5">
          <nav aria-label={t("cleanup.title")} className="flex items-center">
            {groups.map((g) => {
              const Icon = g.icon;
              const active = activeGroup === g.id;
              return (
                <button
                  key={g.id}
                  type="button"
                  aria-current={active ? "page" : undefined}
                  onClick={() => {
                    if (!active) navigate(groupTarget(g));
                  }}
                  className={cn(
                    "relative flex h-[46px] items-center gap-1.5 px-3 text-[13px] transition-colors",
                    active
                      ? "font-semibold text-text-primary after:absolute after:inset-x-0 after:bottom-[2px] after:h-0.5 after:rounded-full after:bg-accent"
                      : "text-text-secondary hover:text-text-primary"
                  )}
                >
                  <Icon className="size-4" aria-hidden="true" />
                  {g.label}
                </button>
              );
            })}
            {fullScanState === "running" ? (
              <button
                type="button"
                onClick={() => navigate("/cleanup")}
                className="ml-auto flex items-center gap-1.5 rounded-md px-2 py-1 text-xs text-text-secondary hover:bg-hover"
              >
                <span className="spinner" aria-hidden="true" />
                {t("cleanup.scanning")}
              </button>
            ) : null}
          </nav>
          <nav
            aria-label={t("cleanup.tab.subnav")}
            className="flex flex-wrap items-center gap-1.5 border-t border-border py-1.5"
          >
            {SUB_LINKS.filter((l) => l.group === activeGroup).map((l) => {
              const Icon = l.icon;
              const active = isSubActive(l.to, l.also, location.pathname);
              return (
                <NavLink
                  key={l.to}
                  to={l.to}
                  end={l.to === "/cleanup"}
                  className={() =>
                    cn(
                      "flex h-7 items-center gap-1.5 rounded-md px-2.5 text-xs transition-colors",
                      active
                        ? "bg-selected font-medium text-text-primary"
                        : "text-text-secondary hover:bg-hover hover:text-text-primary"
                    )
                  }
                  aria-current={active ? "page" : undefined}
                >
                  <Icon className="size-3.5" aria-hidden="true" />
                  {t(l.labelKey)}
                </NavLink>
              );
            })}
          </nav>
        </div>
      </div>
      <div className="flex min-h-0 flex-1 flex-col">
        <Outlet />
      </div>
      <PlanDialog />
      <FilePlanDialog />
      <RecommendedDialog />
    </div>
  );
}
