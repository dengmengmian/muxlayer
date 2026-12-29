import { useEffect } from "react";
import { NavLink, Outlet, useLocation } from "react-router-dom";
import {
  Brush,
  Clock,
  HardDrive,
  Settings as SettingsIcon,
} from "lucide-react";
import { events } from "@/lib/bindings";
import { useI18n } from "@/lib/i18n";
import { useCleanup } from "@/store/cleanup";
import { PlanDialog } from "@/components/cleanup/PlanDialog";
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

export function CleanupLayout() {
  const { t } = useI18n();
  const location = useLocation();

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

  const tabClass = (active: boolean) =>
    cn(
      "relative flex h-11 items-center gap-1.5 px-2.5 text-sm",
      active
        ? "font-semibold text-text-primary"
        : "text-text-secondary hover:text-text-primary"
    );

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex-none border-b border-border px-5">
        <div className="mx-auto flex max-w-[1320px] items-center justify-between gap-3">
          <nav aria-label={t("cleanup.title")} className="flex gap-1">
            <NavLink
              to="/cleanup/dev"
              className={({ isActive }) => tabClass(isActive)}
            >
              <Brush className="size-4" aria-hidden="true" />
              {t("cleanup.tab.dev")}
            </NavLink>
            <NavLink
              to="/cleanup/disk-basic"
              className={({ isActive }) => tabClass(isActive)}
            >
              <HardDrive className="size-4" aria-hidden="true" />
              {t("cleanup.tab.disk")}
            </NavLink>
          </nav>
          <nav
            aria-label={t("cleanup.title")}
            className="flex items-center gap-1"
          >
            <NavLink
              to="/cleanup/history"
              className={({ isActive }) =>
                cn(
                  "flex h-9 items-center gap-1.5 rounded-md px-2.5 text-[13px]",
                  isActive
                    ? "bg-selected font-medium"
                    : "text-text-secondary hover:bg-hover"
                )
              }
            >
              <Clock className="size-4" aria-hidden="true" />
              {t("cleanup.tab.history")}
            </NavLink>
            <NavLink
              to="/cleanup/settings"
              className={({ isActive }) =>
                cn(
                  "flex h-9 items-center gap-1.5 rounded-md px-2.5 text-[13px]",
                  isActive
                    ? "bg-selected font-medium"
                    : "text-text-secondary hover:bg-hover"
                )
              }
            >
              <SettingsIcon className="size-4" aria-hidden="true" />
              {t("cleanup.tab.settings")}
            </NavLink>
          </nav>
        </div>
      </div>
      <div className="flex min-h-0 flex-1 flex-col">
        <Outlet />
      </div>
      <PlanDialog />
    </div>
  );
}
