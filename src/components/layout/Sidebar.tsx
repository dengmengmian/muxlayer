import { useEffect, useState } from "react";
import { NavLink } from "react-router-dom";
import { PanelLeftClose, PanelLeftOpen, Search, Settings } from "lucide-react";
import logo from "@/assets/logo.svg";
import { PRIMARY_NAV, type NavEntry } from "@/app/routes";
import { IconButton } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useSessionAttention } from "@/store/sessionAttention";
import { GatewayMenu } from "./GatewayMenu";

const COLLAPSED_KEY = "agentgate_sidebar_collapsed";
const NARROW_QUERY = "(max-width: 1000px)";
const IS_MAC =
  typeof navigator !== "undefined" && /Mac/i.test(navigator.platform);

function useNarrowWindow(): boolean {
  const [narrow, setNarrow] = useState(
    () => window.matchMedia?.(NARROW_QUERY).matches ?? false
  );
  useEffect(() => {
    const query = window.matchMedia?.(NARROW_QUERY);
    if (!query) return;
    const onChange = () => setNarrow(query.matches);
    query.addEventListener("change", onChange);
    return () => query.removeEventListener("change", onChange);
  }, []);
  return narrow;
}

function itemClass(compact: boolean, isActive: boolean) {
  return cn(
    "relative flex h-8 w-full flex-none items-center gap-2.5 rounded-md px-2",
    compact && "justify-center",
    isActive
      ? "bg-selected font-semibold text-text-primary"
      : "text-text-secondary hover:bg-hover"
  );
}

interface SidebarProps {
  onOpenSearch: () => void;
}

export function Sidebar({ onOpenSearch }: SidebarProps) {
  const { t } = useI18n();
  const waiting = useSessionAttention((s) => s.total) ?? 0;
  const narrow = useNarrowWindow();
  // 没选过时按窗口宽度决定；选过就一直听用户的。
  const [choice, setChoice] = useState<string | null>(() =>
    localStorage.getItem(COLLAPSED_KEY)
  );
  const compact = choice === null ? narrow : choice === "1";
  const toggle = () => {
    const next = compact ? "0" : "1";
    setChoice(next);
    localStorage.setItem(COLLAPSED_KEY, next);
  };

  const link = ({ to, labelKey, icon: Icon }: NavEntry) => (
    <NavLink
      key={to}
      to={to}
      end={to === "/"}
      title={compact ? t(labelKey) : undefined}
      aria-label={t(labelKey)}
      className={({ isActive }) => itemClass(compact, isActive)}
    >
      <Icon className="h-4 w-4 flex-none" />
      {!compact && <span className="truncate">{t(labelKey)}</span>}
      {to === "/sessions" && waiting > 0 && (
        <span
          aria-label={t("shell.waiting", { n: waiting })}
          className={cn(
            "min-w-[18px] rounded-full bg-info px-1 text-center text-xs font-semibold leading-[18px] text-on-accent",
            compact ? "absolute -right-0.5 -top-1" : "ml-auto"
          )}
        >
          {waiting}
        </span>
      )}
    </NavLink>
  );

  return (
    <aside
      className={cn(
        "flex h-full min-h-0 flex-none flex-col border-r border-border bg-sidebar px-2 pb-2 pt-3",
        compact ? "w-14" : "w-[184px]"
      )}
    >
      <div
        className={cn(
          "flex items-center gap-2 pb-3",
          compact ? "flex-col" : "pl-2"
        )}
      >
        <img src={logo} alt="" aria-hidden="true" className="h-6 w-6" />
        {!compact && (
          <span className="min-w-0 flex-1 truncate font-semibold">
            MuxLayer
          </span>
        )}
        <IconButton
          label={t(compact ? "shell.expand" : "shell.collapse")}
          icon={compact ? PanelLeftOpen : PanelLeftClose}
          onClick={toggle}
        />
      </div>
      <GatewayMenu compact={compact} />
      <nav
        aria-label={t("shell.nav")}
        className="flex min-h-0 flex-1 flex-col gap-0.5 overflow-y-auto"
      >
        {PRIMARY_NAV.map(link)}
        <span className="flex-1" />
        <button
          type="button"
          onClick={onOpenSearch}
          aria-label={t("shell.search")}
          title={compact ? t("shell.search") : undefined}
          className={itemClass(compact, false)}
        >
          <Search className="h-4 w-4 flex-none" />
          {!compact && (
            <>
              <span>{t("shell.search")}</span>
              <kbd className="ml-auto font-sans text-xs text-text-muted">
                {IS_MAC ? "⌘K" : "Ctrl K"}
              </kbd>
            </>
          )}
        </button>
        {link({
          to: "/settings",
          labelKey: "shell.settings",
          icon: Settings,
        })}
      </nav>
    </aside>
  );
}
