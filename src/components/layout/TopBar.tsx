import { useEffect, useState } from "react";
import { Link, useLocation } from "react-router-dom";
import { ChevronRight, Moon, PanelLeft, Search, Sun } from "lucide-react";
import { IconButton } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { setThemePreference } from "@/lib/theme";
import { useSidebar, useSidebarCompact } from "@/store/sidebar";

const IS_MAC =
  typeof navigator !== "undefined" && /Mac/i.test(navigator.platform);

function useTheme() {
  const [theme, setTheme] = useState(
    () => document.documentElement.getAttribute("data-theme") ?? "light"
  );
  useEffect(() => {
    const onChange = () =>
      setTheme(document.documentElement.getAttribute("data-theme") ?? "light");
    window.addEventListener("agentgate-theme-changed", onChange);
    return () =>
      window.removeEventListener("agentgate-theme-changed", onChange);
  }, []);
  return [
    theme,
    () => setThemePreference(theme === "dark" ? "light" : "dark"),
  ] as const;
}

/// 顶栏：当前页面名、命令搜索和深浅色切换。
export function TopBar({ onOpenSearch }: { onOpenSearch: () => void }) {
  const { t } = useI18n();
  const { pathname, search } = useLocation();
  const params = new URLSearchParams(search);
  const [theme, toggleTheme] = useTheme();
  const compact = useSidebarCompact();
  const setChoice = useSidebar((state) => state.setChoice);

  const isDiagnostics =
    pathname === "/settings/diagnostics" || pathname === "/diagnostics";
  const isPetChat = pathname === "/settings/pet/chat";
  const extensionSection = pathname.startsWith("/extensions/")
    ? (pathname.split("/")[2] ?? "")
    : "";
  const extensionTitle =
    extensionSection === "skills"
      ? t("ext.skills")
      : extensionSection === "instructions"
        ? t("ext.instructions")
        : null;
  const parent: { to: string; label: string } | null = isDiagnostics
    ? { to: "/requests", label: t("shell.requests") }
    : isPetChat
      ? { to: "/settings", label: t("shell.settings") }
      : extensionTitle
        ? { to: "/extensions/mcp", label: t("shell.extensions") }
        : null;
  const title = (() => {
    if (pathname === "/") return t("shell.lines");
    if (pathname === "/setup") return t("setup.title");
    if (pathname === "/providers") return t("shell.providers");
    if (pathname === "/clients") return t("shell.clients");
    if (extensionTitle) return extensionTitle;
    if (pathname.startsWith("/extensions")) return t("shell.extensions");
    if (pathname === "/agents") return t("shell.agents");
    if (pathname === "/service") return t("shell.service");
    if (pathname === "/sessions") return t("shell.sessions");
    if (pathname === "/requests") {
      return params.get("view") === "usage"
        ? t("shell.usage")
        : t("shell.requests");
    }
    if (pathname === "/usage") return t("shell.usage");
    if (pathname === "/gateway") return t("gw.engine");
    if (isDiagnostics) return t("set.diagnostics");
    if (isPetChat) return t("pet.chat_title");
    if (pathname.startsWith("/settings")) return t("shell.settings");
    return t("shell.lines");
  })();

  return (
    <header className="flex h-[62px] flex-none items-center gap-2.5 border-b border-border bg-bg px-7">
      {compact && (
        <IconButton
          label={t("shell.expand")}
          icon={PanelLeft}
          onClick={() => setChoice("0")}
        />
      )}
      {parent && (
        <>
          <Link to={parent.to} className="link text-[16px]">
            {parent.label}
          </Link>
          <ChevronRight
            className="h-3.5 w-3.5 flex-none text-text-muted"
            aria-hidden="true"
          />
        </>
      )}
      <h1 className="min-w-0 truncate text-[16px] font-semibold tracking-[-0.01em]">
        {title}
      </h1>
      <div className="flex-1" />
      <button
        type="button"
        onClick={onOpenSearch}
        aria-label={t("shell.search_command")}
        className="flex h-[31px] w-[186px] flex-none items-center gap-2 rounded-md border border-border bg-card-secondary px-2.5 text-[13px] text-text-secondary hover:bg-hover max-[720px]:hidden"
      >
        <Search className="h-[15px] w-[15px] flex-none" aria-hidden="true" />
        <span className="truncate">{t("shell.search_command")}</span>
        <kbd className="ml-auto font-sans text-xs text-text-muted">
          {IS_MAC ? "⌘ K" : "Ctrl K"}
        </kbd>
      </button>
      <IconButton
        label={t("shell.theme_toggle")}
        icon={theme === "dark" ? Sun : Moon}
        onClick={toggleTheme}
      />
    </header>
  );
}
