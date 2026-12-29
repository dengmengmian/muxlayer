import { useEffect } from "react";
import { NavLink, Outlet, useLocation } from "react-router-dom";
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
import { PlanDialog } from "@/components/cleanup/PlanDialog";
import { FilePlanDialog } from "@/components/cleanup/FilePlanDialog";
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

export function CleanupLayout() {
  const { t } = useI18n();
  const location = useLocation();
  const activeGroup = groupForPath(location.pathname);

  useEffect(() => {
    void useCleanup.getState().init();
  }, []);

  // Selection is scoped to a page; route changes never carry it across views.
  useEffect(() => {
    useCleanup.getState().clearSelection();
  }, [location.pathname]);

  useEffect(() => {
    const listeners = [
      events.cleanupScanProgress.listen((event) => {
        useCleanup
          .getState()
          .handleScanProgress(event.payload as unknown as ScanProgressPayload);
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

  const groupTabClass = (active: boolean) =>
    cn(
      "relative flex h-11 items-center gap-1.5 px-3 text-sm",
      active
        ? "font-semibold text-text-primary"
        : "text-text-secondary hover:text-text-primary"
    );

  const subTabClass = (active: boolean) =>
    cn(
      "flex h-7 items-center gap-1.5 rounded-md px-2 text-[12px]",
      active
        ? "bg-selected font-medium text-text-primary"
        : "text-text-secondary hover:bg-hover"
    );

  const groups: {
    id: GroupId;
    to: string;
    label: string;
    icon: typeof Brush;
  }[] = [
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
  ];

  const subLinks: {
    group: GroupId;
    to: string;
    label: string;
    icon: typeof Brush;
    also?: string[];
  }[] = [
    {
      group: "clean",
      to: "/cleanup",
      label: t("cleanup.tab.overview"),
      icon: LayoutDashboard,
    },
    {
      group: "clean",
      to: "/cleanup/smart",
      label: t("cleanup.tab.smart"),
      icon: Sparkles,
    },
    {
      group: "clean",
      to: "/cleanup/dev",
      label: t("cleanup.tab.dev"),
      icon: Brush,
      also: ["/cleanup/dev/"],
    },
    {
      group: "apps",
      to: "/cleanup/apps",
      label: t("cleanup.tab.apps"),
      icon: AppWindow,
    },
    {
      group: "apps",
      to: "/cleanup/leftovers",
      label: t("cleanup.tab.leftovers"),
      icon: Trash2,
    },
    {
      group: "apps",
      to: "/cleanup/startup",
      label: t("cleanup.tab.startup"),
      icon: Rocket,
    },
    {
      group: "disk",
      to: "/cleanup/disk",
      label: t("cleanup.tab.diskAnalysis"),
      icon: FolderSearch,
      also: ["/cleanup/disk-basic"],
    },
    {
      group: "disk",
      to: "/cleanup/large",
      label: t("cleanup.tab.large"),
      icon: FileSearch,
    },
    {
      group: "disk",
      to: "/cleanup/duplicates",
      label: t("cleanup.tab.dupes"),
      icon: Copy,
    },
    {
      group: "manage",
      to: "/cleanup/history",
      label: t("cleanup.tab.history"),
      icon: Clock,
    },
    {
      group: "manage",
      to: "/cleanup/quarantine",
      label: t("cleanup.tab.quarantine"),
      icon: ShieldAlert,
    },
    {
      group: "manage",
      to: "/cleanup/settings",
      label: t("cleanup.tab.settings"),
      icon: SettingsIcon,
    },
  ];

  const isSubActive = (to: string, also?: string[]) => {
    const p = location.pathname;
    if (to === "/cleanup") return p === "/cleanup" || p === "/cleanup/";
    if (to === "/cleanup/dev")
      return p === "/cleanup/dev" || p.startsWith("/cleanup/dev/");
    return p === to || (also ?? []).some((a) => p.startsWith(a));
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex-none border-b border-border px-5">
        <div className="mx-auto flex max-w-[1320px] flex-col">
          <nav aria-label={t("cleanup.title")} className="flex gap-1">
            {groups.map((g) => {
              const Icon = g.icon;
              return (
                <NavLink
                  key={g.id}
                  to={g.to}
                  className={() => groupTabClass(activeGroup === g.id)}
                  aria-current={activeGroup === g.id ? "page" : undefined}
                >
                  <Icon className="size-4" aria-hidden="true" />
                  {g.label}
                </NavLink>
              );
            })}
          </nav>
          <nav
            aria-label={t("cleanup.tab.subnav")}
            className="-mt-1 flex flex-wrap items-center gap-1 pb-2"
          >
            {subLinks
              .filter((l) => l.group === activeGroup)
              .map((l) => {
                const Icon = l.icon;
                return (
                  <NavLink
                    key={l.to}
                    to={l.to}
                    end={l.to === "/cleanup"}
                    className={() => subTabClass(isSubActive(l.to, l.also))}
                    aria-current={
                      isSubActive(l.to, l.also) ? "page" : undefined
                    }
                  >
                    <Icon className="size-3.5" aria-hidden="true" />
                    {l.label}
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
    </div>
  );
}
