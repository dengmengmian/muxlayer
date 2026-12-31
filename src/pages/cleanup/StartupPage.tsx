import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  ChevronDown,
  ChevronRight,
  ExternalLink,
  Rocket,
  Settings2,
} from "lucide-react";
import { Button, Tag } from "@/components/ui";
import {
  CleanupPageShell,
  EmptyState,
  IconBadge,
  PageHeader,
  SearchInput,
  Toolbar,
} from "@/components/cleanup/r8";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import { localizeBackendText } from "@/lib/cleanupFormat";
import {
  startupAttentionKey,
  startupKindKey,
  startupStateKey,
} from "@/lib/cleanupR3Format";
import { useI18n } from "@/lib/i18n";
import { useCleanupR3 } from "@/store/cleanupR3";
import type { StartupItem } from "@/types/cleanupR3";
import { AppIcon } from "./AppsPage";

type Filter = "all" | "attention" | "login" | "background" | "system";

function isBackground(item: StartupItem): boolean {
  return (
    item.kind === "launch_agent" ||
    item.kind === "launch_daemon" ||
    item.kind === "daemon" ||
    item.keepAlive === true
  );
}

function isLogin(item: StartupItem): boolean {
  return item.kind === "login_item" || item.runAtLoad === true;
}

function matches(item: StartupItem, filter: Filter): boolean {
  switch (filter) {
    case "attention":
      return item.attention;
    case "login":
      return isLogin(item);
    case "background":
      return isBackground(item);
    case "system":
      return item.isSystem;
    default:
      return true;
  }
}

export function StartupPage() {
  const { t, locale } = useI18n();
  const view = useCleanupR3((s) => s.startup);
  const loading = useCleanupR3((s) => s.startupLoading);
  const error = useCleanupR3((s) => s.startupError);
  const load = useCleanupR3((s) => s.loadStartup);
  const openLoginSettings = useCleanupR3((s) => s.openLoginItemsSettings);
  const [filter, setFilter] = useState<Filter>("all");
  const [query, setQuery] = useState("");
  const [showSystem, setShowSystem] = useState(false);
  const [expanded, setExpanded] = useState<string | null>(null);
  const [showUnchecked, setShowUnchecked] = useState(false);

  useEffect(() => {
    void load();
  }, [load]);

  const scan = view?.scan ?? null;
  const items = useMemo(() => scan?.items ?? [], [scan]);

  const unchecked = useMemo(
    () =>
      items.filter(
        (i) => !i.statusKnown || i.state === "invalid" || i.state === "unknown"
      ),
    [items]
  );

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return items.filter((i) => {
      if (!matches(i, filter)) return false;
      if (!q) return true;
      return (
        i.name.toLowerCase().includes(q) ||
        (i.associatedApp ?? "").toLowerCase().includes(q)
      );
    });
  }, [items, filter, query]);

  const userItems = filtered.filter((i) => !i.isSystem);
  const systemItems = filtered.filter((i) => i.isSystem);
  const attentionCount = items.filter((i) => i.attention && !i.isSystem).length;

  const openSettings = () => {
    void openLoginSettings();
  };

  const reveal = (path: string) => {
    void cleanupApi
      .revealInFinder(path)
      .catch(() => toast("error", t("cleanup.smart.revealFailed")));
  };

  const renderItem = (item: StartupItem) => {
    const open = expanded === item.id;
    const appPath = item.associatedApp;
    return (
      <li key={item.id}>
        <div
          className="flex cursor-pointer items-center gap-3 border-b border-border px-4 py-3 last:border-b-0 hover:bg-hover"
          role="button"
          tabIndex={0}
          onClick={() => setExpanded(open ? null : item.id)}
          onKeyDown={(e) => {
            if (e.key === "Enter" || e.key === " ") {
              e.preventDefault();
              setExpanded(open ? null : item.id);
            }
          }}
        >
          {appPath ? (
            <AppIcon app={{ path: appPath, name: item.name }} size={34} />
          ) : (
            <IconBadge
              icon={Rocket}
              tone={item.attention ? "amber" : "neutral"}
            />
          )}
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-1.5">
              <span className="truncate text-[13px] font-semibold">
                {item.name}
              </span>
              {item.attention ? (
                <Tag tone="warn">{t("cleanup.r8.startup.attention")}</Tag>
              ) : null}
            </div>
            <div className="mt-0.5 flex flex-wrap items-center gap-x-2 text-[11px] text-text-secondary">
              {isLogin(item) ? (
                <span>{t("cleanup.r8.startup.loginOn")}</span>
              ) : isBackground(item) ? (
                <span>{t("cleanup.r8.startup.background")}</span>
              ) : (
                <span>{t(startupKindKey(item.kind), item.kind)}</span>
              )}
              <span className="text-text-muted">
                {t(startupStateKey(item.state), item.state)}
              </span>
            </div>
            {item.attentionReasons.length > 0 ? (
              <div className="mt-1 flex flex-wrap gap-1">
                {item.attentionReasons.map((r) => (
                  <span key={r} className="text-[11px] text-warning">
                    {t(startupAttentionKey(r), r)}
                  </span>
                ))}
              </div>
            ) : null}
          </div>
          {open ? (
            <ChevronDown
              className="size-4 flex-none text-text-muted"
              aria-hidden
            />
          ) : (
            <ChevronRight
              className="size-4 flex-none text-text-muted"
              aria-hidden
            />
          )}
        </div>
        {open ? (
          <div className="border-b border-border bg-card-secondary px-4 py-2.5 text-[11px] text-text-secondary">
            <div className="flex flex-wrap gap-x-4 gap-y-1">
              <span>
                {t("cleanup.startup.capability", {
                  value: t(
                    `cleanup.startup.capTag.${item.capability}`,
                    item.capability
                  ),
                })}
              </span>
              {item.appInstalled !== null ? (
                <span>
                  {item.appInstalled
                    ? t("cleanup.startup.hostInstalled")
                    : t("cleanup.startup.hostMissing")}
                </span>
              ) : null}
              <span>{t(startupKindKey(item.kind), item.kind)}</span>
            </div>
            {item.notes.length > 0 ? (
              <div className="mt-1 space-y-0.5">
                {item.notes.map((n, i) => (
                  <div key={i}>· {localizeBackendText(n, locale)}</div>
                ))}
              </div>
            ) : null}
            <div className="mt-1.5 flex flex-wrap gap-1.5">
              {item.actionHint === "open_login_items_settings" ? (
                <Button
                  kind="default"
                  className="!h-7 !px-2.5 !text-[11px]"
                  onClick={openSettings}
                >
                  <Settings2 className="size-3" aria-hidden />
                  {t("cleanup.r8.startup.goSettings")}
                </Button>
              ) : (
                <Button
                  kind="default"
                  className="!h-7 !px-2.5 !text-[11px]"
                  onClick={() => reveal(item.path)}
                >
                  {t("cleanup.r8.reveal")}
                </Button>
              )}
              {item.associatedApp ? (
                <Button
                  kind="ghost"
                  className="!h-7 !px-2.5 !text-[11px]"
                  onClick={() => reveal(item.associatedApp!)}
                >
                  {t("cleanup.startup.app")}
                </Button>
              ) : null}
            </div>
          </div>
        ) : null}
      </li>
    );
  };

  const headerActions = (
    <Button kind="primary" onClick={openSettings}>
      <ExternalLink className="size-3.5" aria-hidden />
      {t("cleanup.r8.startup.goSettings")}
    </Button>
  );

  return (
    <CleanupPageShell>
      <PageHeader
        title={t("cleanup.r8.startup.title")}
        subtitle={t("cleanup.r8.startup.desc")}
        actions={headerActions}
      />
      {error ? (
        <div className="cleanup-notice" role="alert">
          {localizeBackendText(error, locale)}
        </div>
      ) : null}
      {loading && !scan ? (
        <div className="cleanup-panel flex items-center gap-2 px-4 py-10 text-sm text-text-secondary">
          <span className="spinner" aria-hidden />
          {t("cleanup.scanning")}
        </div>
      ) : null}

      {scan ? (
        <>
          {scan.warnings.length > 0 || unchecked.length > 0 ? (
            <div className="cleanup-notice items-center" role="status">
              <span className="flex-1">
                {t("cleanup.r8.apps.uncheckedError", {
                  n: Math.max(scan.warnings.length, unchecked.length),
                })}
              </span>
              <button
                type="button"
                className="text-xs font-medium underline"
                onClick={() => setShowUnchecked((v) => !v)}
              >
                {t("cleanup.r8.apps.viewDetails")}
              </button>
            </div>
          ) : null}
          {showUnchecked ? (
            <div className="cleanup-panel mb-3 px-4 py-2 text-xs text-text-secondary">
              {scan.warnings.map((w, i) => (
                <div key={`w-${i}`} className="py-0.5">
                  {localizeBackendText(w, locale)}
                </div>
              ))}
              {unchecked.slice(0, 10).map((i) => (
                <div key={i.id} className="py-0.5">
                  {i.name} · {t(startupStateKey(i.state), i.state)}
                </div>
              ))}
            </div>
          ) : null}

          <Toolbar>
            <SearchInput
              value={query}
              onChange={setQuery}
              placeholder={t("cleanup.startup.searchPlaceholder")}
            />
            <select
              className="cleanup-select"
              aria-label={t("cleanup.startup.filterLabel")}
              value={filter}
              onChange={(e) => setFilter(e.target.value as Filter)}
            >
              <option value="all">{t("cleanup.startup.filter.all")}</option>
              <option value="attention">
                {t("cleanup.r8.startup.attention")} ({attentionCount})
              </option>
              <option value="login">{t("cleanup.r8.startup.loginOn")}</option>
              <option value="background">
                {t("cleanup.r8.startup.background")}
              </option>
              <option value="system">
                {t("cleanup.r8.startup.systemTitle")}
              </option>
            </select>
          </Toolbar>

          {userItems.length === 0 && systemItems.length === 0 ? (
            <EmptyState
              icon={Rocket}
              title={t("cleanup.r8.noMatch")}
              description={t("cleanup.r8.startup.desc")}
            />
          ) : (
            <>
              {userItems.length > 0 ? (
                <ul className="cleanup-panel">{userItems.map(renderItem)}</ul>
              ) : null}
              {systemItems.length > 0 ? (
                <div className="mt-4">
                  {filter !== "system" ? (
                    <button
                      type="button"
                      className="mb-2 flex items-center gap-1.5 text-xs font-medium text-text-secondary hover:text-text-primary"
                      onClick={() => setShowSystem((v) => !v)}
                    >
                      {showSystem ? (
                        <ChevronDown className="size-3.5" aria-hidden />
                      ) : (
                        <ChevronRight className="size-3.5" aria-hidden />
                      )}
                      {t("cleanup.r8.startup.systemTitle")} (
                      {systemItems.length})
                    </button>
                  ) : null}
                  {showSystem || filter === "system" ? (
                    <ul className="cleanup-panel">
                      {systemItems.map(renderItem)}
                    </ul>
                  ) : null}
                </div>
              ) : null}
            </>
          )}

          <div className="mt-4 flex flex-wrap items-center gap-2 text-xs text-text-secondary">
            <AlertTriangle className="size-3.5" aria-hidden />
            {t("cleanup.r8.startup.manageHint")}
          </div>
        </>
      ) : null}
    </CleanupPageShell>
  );
}

export default StartupPage;
