import { useState } from "react";
import { Link, NavLink, useLocation } from "react-router-dom";
import { PanelLeft, Settings, Plus } from "lucide-react";
import { CLIENTS_NAV, PRIMARY_NAV, type NavEntry } from "@/app/routes";
import { IconButton } from "@/components/ui";
import { ToolLogo, BrandMark } from "@/components/ui/ToolLogo";
import { isConnected, useClients } from "@/store/clients";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useSessionAttention } from "@/store/sessionAttention";
import { useSidebarCompact, useSidebar } from "@/store/sidebar";
import { GatewayMenu } from "./GatewayMenu";

function itemClass(compact: boolean, active: boolean) {
  return cn(
    "side-nav-item relative flex h-8 items-center gap-2.5 rounded-md px-2 text-sm",
    compact ? "justify-center" : "-mx-2",
    active
      ? "bg-bg shadow-hairline font-medium text-text-primary"
      : "text-text-secondary hover:bg-hover hover:text-text-primary"
  );
}

export function Sidebar() {
  const { t } = useI18n();
  const { pathname, search } = useLocation();
  const [networkPath, setNetworkPath] = useState("/network/proxy");
  if (pathname.startsWith("/network/") && pathname !== networkPath) {
    setNetworkPath(pathname);
  }
  const current =
    pathname === "/" ? new URLSearchParams(search).get("client") : null;
  const clients = useClients((s) => s.value);
  const activeClients = (clients ?? []).filter(({ status }) =>
    isConnected(status)
  );
  const waiting = useSessionAttention((s) => s.total) ?? 0;
  const compact = useSidebarCompact();
  const setChoice = useSidebar((s) => s.setChoice);
  const link = ({ to, labelKey, icon: Icon }: NavEntry) => (
    <NavLink
      key={to}
      to={to === "/network/proxy" ? networkPath : to}
      end={to === "/"}
      title={compact ? t(labelKey) : undefined}
      aria-label={t(labelKey)}
      className={({ isActive }) =>
        itemClass(
          compact,
          (isActive && !current) ||
            (to === "/requests" &&
              (pathname === "/usage" || pathname === "/diagnostics")) ||
            (to === "/agents" && pathname === "/service") ||
            (to.startsWith("/network/") && pathname.startsWith("/network/"))
        )
      }
    >
      {({ isActive }) => (
        <>
          <Icon
            className={cn("size-4 flex-none", !isActive && "text-text-muted")}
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
        "flex min-h-0 flex-none flex-col bg-sidebar py-4",
        compact ? "w-14 px-2" : "w-[240px] px-4"
      )}
    >
      <div
        className={cn(
          "flex flex-none items-center gap-2.5 mb-2 h-10",
          compact && "justify-center"
        )}
      >
        <BrandMark />
        {!compact && (
          <>
            <span className="flex-1 text-base font-semibold tracking-[-.03em]">
              MuxLayer
            </span>
            <IconButton
              label={t("shell.collapse")}
              icon={PanelLeft}
              onClick={() => setChoice("1")}
            />
          </>
        )}
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto -mx-3 px-3 py-1">
        <nav aria-label={t("shell.nav")}>{PRIMARY_NAV.map(link)}</nav>
        <nav aria-label={t("shell.tools")} className="mt-5">
          <NavLink
            to={CLIENTS_NAV.to}
            title={t("shell.clients")}
            aria-label={t("shell.clients")}
            className={cn(
              itemClass(compact, pathname === "/clients"),
              "text-xs"
            )}
          >
            {!compact && <span className="flex-1">{t("shell.tools")}</span>}
            <Plus className="size-4" />
          </NavLink>
          {activeClients.map(({ entry, status }) => (
            <Link
              aria-current={current === entry.id ? "page" : undefined}
              key={entry.id}
              to={"/?client=" + encodeURIComponent(entry.id)}
              aria-label={entry.display_name}
              title={
                entry.display_name + " · " + t(`client.state.${status.state}`)
              }
              className={itemClass(compact, current === entry.id)}
            >
              <ToolLogo name={entry.display_name} id={entry.id} size={20} />
              {!compact && (
                <span className="truncate">{entry.display_name}</span>
              )}
              {status.state.startsWith("stale_") && (
                <span className="ml-auto text-warning">!</span>
              )}
            </Link>
          ))}
        </nav>
      </div>
      <div className="flex flex-none flex-col gap-2 pt-3">
        <GatewayMenu compact={compact} />
        {link({ to: "/settings", labelKey: "shell.settings", icon: Settings })}
      </div>
    </aside>
  );
}
