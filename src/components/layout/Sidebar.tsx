import { useEffect, useState } from "react";
import { NavLink, useLocation, useNavigate } from "react-router-dom";
import { PanelLeftClose, Settings } from "lucide-react";
import { ENGINE_NAV, NAV_GROUPS, type NavEntry } from "@/app/routes";
import { Dot, IconButton, type Tone } from "@/components/ui";
import * as api from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { usePolling } from "@/lib/usePolling";
import { cn } from "@/lib/utils";
import { useSessionAttention } from "@/store/sessionAttention";
import { useSidebarCompact, useSidebar } from "@/store/sidebar";
import { GatewayMenu } from "./GatewayMenu";

const SERVICE_POLL_MS = 12_000;

function itemClass(compact: boolean, isActive: boolean) {
  return cn(
    "side-nav-item relative flex h-[38px] w-full flex-none items-center gap-3 rounded-md px-3 text-sm",
    compact && "justify-center px-0",
    isActive
      ? "bg-selected font-semibold text-accent"
      : "text-text-primary hover:bg-hover"
  );
}

export function Sidebar() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const { pathname } = useLocation();
  const waiting = useSessionAttention((s) => s.total) ?? 0;
  const compact = useSidebarCompact();
  const setChoice = useSidebar((state) => state.setChoice);
  const [serviceRunning, setServiceRunning] = useState(false);
  const toggle = () => setChoice(compact ? "0" : "1");

  useEffect(() => {
    let isCurrent = true;
    const load = () => {
      Promise.resolve()
        .then(() => api.getGatewayManagerStatus())
        .then(
          (value) => isCurrent && setServiceRunning(!!value?.agent?.running)
        )
        .catch(() => {});
    };
    load();
    return () => {
      isCurrent = false;
    };
  }, []);
  usePolling(() => {
    Promise.resolve()
      .then(() => api.getGatewayManagerStatus())
      .then((value) => setServiceRunning(!!value?.agent?.running))
      .catch(() => {});
  }, SERVICE_POLL_MS);

  const link = ({ to, labelKey, icon: Icon }: NavEntry) => (
    <NavLink
      key={to}
      to={to}
      end={to === "/"}
      title={compact ? t(labelKey) : undefined}
      aria-label={t(labelKey)}
      className={({ isActive }) => itemClass(compact, isActive)}
    >
      {({ isActive }) => (
        <>
          <Icon
            className={cn(
              "h-[18px] w-[18px] flex-none",
              !isActive && "text-text-secondary"
            )}
          />
          {!compact && <span className="truncate">{t(labelKey)}</span>}
          {to === "/sessions" && waiting > 0 && (
            <span
              aria-label={t("shell.waiting", { n: waiting })}
              className={cn(
                "min-w-[18px] rounded-md bg-accent px-1.5 text-center text-xs font-semibold leading-[18px] text-on-accent",
                compact ? "absolute -right-0.5 -top-1" : "ml-auto"
              )}
            >
              {waiting}
            </span>
          )}
        </>
      )}
    </NavLink>
  );

  return (
    <aside
      className={cn(
        "flex h-full min-h-0 flex-none flex-col border-r border-border bg-sidebar pb-3.5",
        compact
          ? "w-[62px] px-2"
          : "w-[200px] px-3 max-[1130px]:w-[166px] max-[1130px]:px-1.5"
      )}
    >
      <div
        className={cn(
          "flex flex-none items-center gap-2",
          compact ? "flex-col justify-center gap-1 py-2" : "h-[62px] px-[7px]"
        )}
      >
        <svg
          width="28"
          height="28"
          viewBox="0 0 32 32"
          aria-hidden="true"
          className="flex-none text-accent"
        >
          <path
            fill="currentColor"
            d="M2 23 9 5h6L8 23zm9 4 9-22h6l-9 22zM21 27l6-14 4 10-2 4z"
          />
        </svg>
        {!compact && (
          <span className="min-w-0 flex-1 truncate text-[18px] font-semibold tracking-[-0.03em]">
            MuxLayer
          </span>
        )}
        {!compact && (
          <IconButton
            label={t("shell.collapse")}
            icon={PanelLeftClose}
            onClick={toggle}
          />
        )}
      </div>
      <nav
        aria-label={t("shell.nav")}
        className="min-h-0 flex-1 overflow-y-auto"
      >
        {NAV_GROUPS.map((group, index) => (
          <section
            key={group.labelKey}
            className={cn(
              "side-group mt-4",
              index === 0 && "mt-1",
              compact && "border-b border-border pb-2 last:border-b-0"
            )}
          >
            {!compact && (
              <small className="side-group-label mb-[7px] block px-3 text-xs font-medium tracking-[0.05em] text-text-secondary">
                {t(group.labelKey)}
              </small>
            )}
            {group.entries.map(link)}
          </section>
        ))}
      </nav>
      <div className="flex flex-none flex-col gap-0.5 border-t border-border pt-2.5">
        <GatewayMenu compact={compact} />
        <EngineRow
          compact={compact}
          icon={ENGINE_NAV.service.icon}
          label={t("shell.service")}
          tone={serviceRunning ? "live" : "neutral"}
          active={pathname === ENGINE_NAV.service.to}
          onClick={() => navigate(ENGINE_NAV.service.to)}
        />
        {link({
          to: "/settings",
          labelKey: "shell.settings",
          icon: Settings,
        })}
      </div>
    </aside>
  );
}

function EngineRow({
  compact,
  icon: Icon,
  label,
  tone,
  active = false,
  onClick,
}: {
  compact: boolean;
  icon: typeof ENGINE_NAV.service.icon;
  label: string;
  tone: Tone;
  active?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      onClick={onClick}
      title={label}
      aria-label={label}
      className={cn(
        "side-nav-item flex h-[34px] w-full flex-none items-center gap-3 rounded-md px-3 text-left text-[13px] hover:bg-hover",
        active ? "bg-selected font-semibold text-accent" : "text-text-primary",
        compact && "justify-center px-0"
      )}
    >
      <Icon
        className={cn(
          "h-[18px] w-[18px] flex-none",
          !active && "text-text-secondary"
        )}
      />
      {!compact && <span className="min-w-0 flex-1 truncate">{label}</span>}
      <Dot tone={tone} />
    </button>
  );
}
