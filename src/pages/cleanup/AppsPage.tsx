import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  AppWindow,
  CheckCircle2,
  ExternalLink,
  RefreshCw,
  Search,
  ShieldCheck,
  X,
} from "lucide-react";
import { Button, IconButton, Notice, Segmented, Tag } from "@/components/ui";
import { Checkbox } from "@/components/cleanup/Bits";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import { cleanupR3Api } from "@/lib/cleanupR3Api";
import {
  formatBytes,
  relativeTime,
  localizeBackendText,
} from "@/lib/cleanupFormat";
import {
  appBlockedKey,
  appCategoryKey,
  appSourceKey,
  associatedReasonKey,
  evidenceKey,
  officialReasonKey,
} from "@/lib/cleanupR3Format";
import { useI18n } from "@/lib/i18n";
import {
  bundleSelectable,
  useCleanupR3,
  type AppMode,
} from "@/store/cleanupR3";
import type { AppInfo, AssociationItem } from "@/types/cleanupR3";
import { cn } from "@/lib/utils";

// R7: bounded icon cache (LRU eviction) so navigating between pages or
// refreshing apps never grows the WebContent heap without limit. Failures are
// not cached permanently (a transient IPC error can be retried next mount).
const ICON_CACHE_LIMIT = 256;
const iconCache = new Map<string, string | null>();
const iconPending = new Map<string, Promise<string | null>>();

function cacheIcon(path: string, value: string | null) {
  if (iconCache.has(path)) iconCache.delete(path);
  iconCache.set(path, value);
  while (iconCache.size > ICON_CACHE_LIMIT) {
    const oldest = iconCache.keys().next().value;
    if (oldest === undefined) break;
    iconCache.delete(oldest);
  }
}

function loadIcon(path: string): Promise<string | null> {
  if (iconCache.has(path)) return Promise.resolve(iconCache.get(path) ?? null);
  const pending = iconPending.get(path);
  if (pending) return pending;
  const req = cleanupR3Api
    .appIcon(path)
    .then((v) => {
      if (v) cacheIcon(path, v);
      iconPending.delete(path);
      return v;
    })
    .catch(() => {
      iconPending.delete(path);
      return null;
    });
  iconPending.set(path, req);
  return req;
}

export function AppIcon({
  app,
  size = 36,
}: {
  app: Pick<AppInfo, "path" | "name">;
  size?: number;
}) {
  const [url, setUrl] = useState<string | null>(
    () => iconCache.get(app.path) ?? null
  );
  useEffect(() => {
    if (iconCache.has(app.path)) {
      setUrl(iconCache.get(app.path) ?? null);
      return;
    }
    let alive = true;
    void loadIcon(app.path).then((v) => {
      if (alive) setUrl(v);
    });
    return () => {
      alive = false;
    };
  }, [app.path]);
  if (url) {
    return (
      <img
        src={url}
        alt=""
        width={size}
        height={size}
        className="flex-none rounded-md object-contain"
        style={{ width: size, height: size }}
      />
    );
  }
  const letter = (app.name || "?").trim().slice(0, 1).toUpperCase();
  return (
    <span
      aria-hidden="true"
      className="flex flex-none items-center justify-center rounded-md bg-selected text-sm font-semibold text-text-secondary"
      style={{ width: size, height: size, fontSize: Math.max(12, size * 0.42) }}
    >
      {letter}
    </span>
  );
}

type Filter = "user" | "running" | "special" | "system" | "all";
type Sort = "name" | "size" | "recent";

function matchesFilter(app: AppInfo, filter: Filter): boolean {
  switch (filter) {
    case "user":
      return !app.isSystem;
    case "running":
      return app.isRunning;
    case "special":
      return app.officialUninstall || app.sensitive || app.protected;
    case "system":
      return app.isSystem;
    default:
      return true;
  }
}

export function AppsPage() {
  const { t, locale } = useI18n();
  const appsView = useCleanupR3((s) => s.apps);
  const appsLoading = useCleanupR3((s) => s.appsLoading);
  const appsError = useCleanupR3((s) => s.appsError);
  const appsStale = useCleanupR3((s) => s.apps?.stale ?? false);
  const loadApps = useCleanupR3((s) => s.loadApps);
  const assoc = useCleanupR3((s) => s.assoc);
  const assocLoading = useCleanupR3((s) => s.assocLoading);
  const assocError = useCleanupR3((s) => s.assocError);
  const assocAppId = useCleanupR3((s) => s.assocAppId);
  const openApp = useCleanupR3((s) => s.openApp);
  const scanAssociations = useCleanupR3((s) => s.scanAssociations);
  const appMode = useCleanupR3((s) => s.appMode);
  const setAppMode = useCleanupR3((s) => s.setAppMode);
  const bundleSelected = useCleanupR3((s) => s.bundleSelected);
  const setBundleSelected = useCleanupR3((s) => s.setBundleSelected);
  const assocSelected = useCleanupR3((s) => s.assocSelected);
  const toggleAssoc = useCleanupR3((s) => s.toggleAssoc);
  const createAppPlan = useCleanupR3((s) => s.createAppPlan);
  const planBusy = useCleanupR3((s) => s.filePlanBusy);
  const planError = useCleanupR3((s) => s.filePlanError);
  const clearPlanError = useCleanupR3((s) => s.clearFilePlanError);

  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<Filter>("user");
  const [sort, setSort] = useState<Sort>("name");

  useEffect(() => {
    void loadApps();
  }, [loadApps]);

  const apps = useMemo(() => {
    const list = appsView?.apps ?? [];
    const q = query.trim().toLowerCase();
    const filtered = list.filter((a) => {
      if (!matchesFilter(a, filter)) return false;
      if (!q) return true;
      return (
        a.name.toLowerCase().includes(q) ||
        (a.bundleId ?? "").toLowerCase().includes(q) ||
        a.path.toLowerCase().includes(q) ||
        (a.signer ?? "").toLowerCase().includes(q)
      );
    });
    const sorted = [...filtered];
    if (sort === "size") {
      sorted.sort(
        (a, b) =>
          b.size.allocatedBytes - a.size.allocatedBytes ||
          a.name.localeCompare(b.name)
      );
    } else if (sort === "recent") {
      sorted.sort((a, b) => {
        const am = a.lastUsedMs ?? -1;
        const bm = b.lastUsedMs ?? -1;
        if (am === bm) return a.name.localeCompare(b.name);
        return bm - am;
      });
    } else {
      sorted.sort(
        (a, b) => a.name.localeCompare(b.name) || a.path.localeCompare(b.path)
      );
    }
    return sorted;
  }, [appsView, query, filter, sort]);

  const counts = useMemo(() => {
    const list = appsView?.apps ?? [];
    return {
      all: list.length,
      user: list.filter((a) => !a.isSystem).length,
      running: list.filter((a) => a.isRunning).length,
      special: list.filter(
        (a) => a.officialUninstall || a.sensitive || a.protected
      ).length,
      system: list.filter((a) => a.isSystem).length,
    };
  }, [appsView]);

  const inspectorApp = assoc?.app ?? null;
  const runningLive = assoc?.scan.appRunning ?? false;
  const canBundle = assoc ? bundleSelectable(assoc.app, assoc.scan) : false;
  const bundleBlockedReason = (() => {
    if (!assoc) return null;
    const a = assoc.app;
    if (a.isSystem) return "system";
    if (a.isSelf) return "self";
    if (a.protected) return "protected";
    if (a.officialUninstall) return "official_uninstaller";
    if (a.incompleteBundle) return "incomplete_bundle";
    if (runningLive) return "running";
    if (!assoc.scan.runningKnown) return "app_running_unknown";
    if (a.blockedReasons.includes("permission")) return "permission";
    return null;
  })();

  const selectedCount = (bundleSelected ? 1 : 0) + assocSelected.size;
  const selectedRelatedBytes = assoc
    ? assoc.scan.items
        .filter((i) => assocSelected.has(i.id))
        .reduce((s, i) => s + i.allocatedBytes, 0)
    : 0;
  const bundleBytes =
    bundleSelected && assoc ? assoc.app.size.allocatedBytes : 0;

  const reveal = (path: string) => {
    void cleanupApi
      .revealInFinder(path)
      .catch(() => toast("error", t("cleanup.smart.revealFailed")));
  };

  const renderAssocItem = (item: AssociationItem) => {
    const checked = assocSelected.has(item.id);
    const disabled =
      !item.selectable ||
      runningLive ||
      item.systemLevel ||
      item.shared ||
      item.protected;
    return (
      <li key={item.id} className="px-3 py-2">
        <div className="flex items-start gap-2">
          <div className="mt-0.5">
            <Checkbox
              checked={checked && !disabled}
              disabled={disabled}
              label={item.label}
              onChange={(c) => toggleAssoc(item.id, c)}
            />
          </div>
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-1.5">
              <span
                className="truncate text-[13px] font-medium"
                title={item.label}
              >
                {item.label}
              </span>
              <Tag tone="neutral">
                {t(appCategoryKey(item.category), item.category)}
              </Tag>
              <Tag
                tone={
                  item.evidence === "exact_bundle_id" ||
                  item.evidence === "container_metadata" ||
                  item.evidence === "app_group_entitlement" ||
                  item.evidence === "launch_agent_program"
                    ? "live"
                    : item.evidence === "strong_label" ||
                        item.evidence === "container_name_only"
                      ? "neutral"
                      : item.evidence === "heuristic"
                        ? "warn"
                        : "bad"
                }
              >
                {t(evidenceKey(item.evidence), item.evidence)}
              </Tag>
              {item.shared && <Tag tone="bad">{t("cleanup.apps.shared")}</Tag>}
              {item.protected && (
                <Tag tone="warn">{t("cleanup.apps.protectedTag")}</Tag>
              )}
              {item.systemLevel && (
                <Tag tone="wait">{t("cleanup.apps.adminOnly")}</Tag>
              )}
              {item.category === "container" &&
                !item.defaultSelectedDeep &&
                item.selectable && (
                  <Tag tone="warn">{t("cleanup.apps.userData")}</Tag>
                )}
            </div>
            <div
              className="truncate font-mono text-[11px] text-text-muted"
              title={item.path}
            >
              {item.path}
            </div>
            <div className="mt-0.5 flex flex-wrap items-center gap-x-2 text-[11px] text-text-secondary">
              <span>
                {t(
                  associatedReasonKey(item.reason),
                  localizeBackendText(item.reason, locale)
                )}
              </span>
              {!item.accessible && (
                <span className="text-warning">
                  {t("cleanup.apps.inaccessible")}
                </span>
              )}
              {item.defaultSelectedDeep && item.selectable && (
                <span className="text-success">
                  {t("cleanup.apps.deepDefault")}
                </span>
              )}
            </div>
            {item.notes.length > 0 && (
              <div className="mt-0.5 text-[11px] text-text-muted">
                {item.notes.map((n, i) => (
                  <div key={i}>· {localizeBackendText(n, locale)}</div>
                ))}
              </div>
            )}
          </div>
          <div className="flex flex-none flex-col items-end gap-1">
            <span className="text-xs font-medium tabular-nums">
              {item.sizeKnown ? formatBytes(item.allocatedBytes) : "—"}
            </span>
            <Button
              kind="ghost"
              className="h-6 px-1.5"
              title={t("cleanup.apps.reveal")}
              onClick={() => reveal(item.path)}
            >
              <ExternalLink className="size-3.5" />
            </Button>
          </div>
        </div>
      </li>
    );
  };

  const modeOptions: readonly (readonly [AppMode, string])[] = [
    ["normal", t("cleanup.apps.mode.normal")],
    ["deep", t("cleanup.apps.mode.deep")],
    ["custom", t("cleanup.apps.mode.custom")],
  ];

  return (
    <div className="flex min-h-0 flex-1">
      <div className="flex min-w-0 flex-1 flex-col overflow-hidden">
        <div className="min-h-0 flex-1 overflow-y-auto px-5">
          <div className="mx-auto max-w-[1320px] pb-8 pt-4">
            <div className="flex flex-wrap items-start justify-between gap-2">
              <div>
                <h2 className="text-[17px] font-semibold">
                  {t("cleanup.apps.title")}
                </h2>
                <p className="mt-0.5 text-xs text-text-secondary">
                  {t("cleanup.apps.subtitle")}
                </p>
              </div>
              <Button
                kind="default"
                busy={appsLoading}
                onClick={() => void loadApps(true)}
              >
                <RefreshCw className="size-3.5" />
                {t("cleanup.apps.refresh")}
              </Button>
            </div>

            {appsError && (
              <div className="mt-3">
                <Notice tone="bad">
                  {localizeBackendText(appsError, locale)}
                </Notice>
              </div>
            )}
            {appsView?.stale && (
              <div className="mt-3">
                <Notice
                  tone="warn"
                  action={
                    <Button kind="default" onClick={() => void loadApps(true)}>
                      {t("cleanup.apps.refresh")}
                    </Button>
                  }
                >
                  {t("cleanup.apps.staleBanner")}
                </Notice>
              </div>
            )}
            {appsView && !appsView.runningKnown && appsView.loaded && (
              <div className="mt-3">
                <Notice tone="warn">{t("cleanup.apps.runningUnknown")}</Notice>
              </div>
            )}
            {appsView && appsView.errors.length > 0 && (
              <div className="mt-3">
                <Notice tone="warn">
                  {t("cleanup.apps.scanWarnings", {
                    n: appsView.errors.length,
                  })}
                </Notice>
              </div>
            )}

            {appsLoading && !appsView?.loaded && (
              <div className="mt-6 flex items-center gap-2 rounded-lg border border-border bg-card px-4 py-6 text-sm text-text-secondary">
                <span className="spinner" aria-hidden="true" />
                {t("cleanup.apps.scanning")}
              </div>
            )}

            {appsView?.loaded && (
              <>
                <div className="mt-3 flex flex-wrap items-center gap-2">
                  <div className="relative flex min-w-[180px] flex-1 items-center">
                    <Search
                      className="pointer-events-none absolute left-2.5 size-3.5 text-text-muted"
                      aria-hidden="true"
                    />
                    <input
                      type="search"
                      value={query}
                      onChange={(e) => setQuery(e.target.value)}
                      placeholder={t("cleanup.apps.searchPlaceholder")}
                      aria-label={t("cleanup.apps.searchPlaceholder")}
                      className="h-8 w-full rounded-md border border-border bg-card pl-8 pr-2 text-[13px] outline-none focus-visible:outline-2 focus-visible:outline-accent"
                    />
                  </div>
                  <select
                    aria-label={t("cleanup.apps.filterLabel")}
                    value={filter}
                    onChange={(e) => setFilter(e.target.value as Filter)}
                    className="h-8 rounded-md border border-border bg-card px-2 text-[13px]"
                  >
                    <option value="user">
                      {t("cleanup.apps.filter.user", { n: counts.user })}
                    </option>
                    <option value="all">
                      {t("cleanup.apps.filter.all", { n: counts.all })}
                    </option>
                    <option value="running">
                      {t("cleanup.apps.filter.running", { n: counts.running })}
                    </option>
                    <option value="special">
                      {t("cleanup.apps.filter.special", { n: counts.special })}
                    </option>
                    <option value="system">
                      {t("cleanup.apps.filter.system", { n: counts.system })}
                    </option>
                  </select>
                  <select
                    aria-label={t("cleanup.apps.sortLabel")}
                    value={sort}
                    onChange={(e) => setSort(e.target.value as Sort)}
                    className="h-8 rounded-md border border-border bg-card px-2 text-[13px]"
                  >
                    <option value="name">{t("cleanup.apps.sort.name")}</option>
                    <option value="size">{t("cleanup.apps.sort.size")}</option>
                    <option value="recent">
                      {t("cleanup.apps.sort.recent")}
                    </option>
                  </select>
                </div>

                {apps.length === 0 ? (
                  <div className="mt-4 flex flex-col items-center gap-1.5 rounded-lg border border-border bg-card px-6 py-10 text-center">
                    <AppWindow
                      className="size-5 text-text-muted"
                      aria-hidden="true"
                    />
                    <h3 className="text-sm font-semibold">
                      {t("cleanup.apps.emptyTitle")}
                    </h3>
                    <p className="text-xs text-text-secondary">
                      {query
                        ? t("cleanup.apps.emptySearch")
                        : t("cleanup.apps.emptyDesc")}
                    </p>
                  </div>
                ) : (
                  <ul className="mt-3 divide-y divide-border overflow-hidden rounded-lg border border-border bg-card">
                    {apps.map((app) => {
                      const active = assocAppId === app.id;
                      return (
                        <li key={app.id}>
                          <button
                            type="button"
                            onClick={() => {
                              clearPlanError();
                              void openApp(app.id);
                            }}
                            className={cn(
                              "flex w-full items-center gap-3 px-3 py-2.5 text-left transition-colors",
                              active ? "bg-selected" : "hover:bg-hover"
                            )}
                          >
                            <AppIcon app={app} size={36} />
                            <div className="min-w-0 flex-1">
                              <div className="flex flex-wrap items-center gap-1.5">
                                <span
                                  className="truncate text-[13px] font-semibold"
                                  title={app.name}
                                >
                                  {app.name}
                                </span>
                                {app.version && (
                                  <span className="text-[11px] tabular-nums text-text-secondary">
                                    v{app.version}
                                  </span>
                                )}
                                {app.isRunning && (
                                  <Tag tone="live">
                                    {t("cleanup.apps.running")}
                                  </Tag>
                                )}
                                {app.isSystem && (
                                  <Tag tone="neutral">
                                    {t("cleanup.apps.systemTag")}
                                  </Tag>
                                )}
                                {app.isSelf && (
                                  <Tag tone="neutral">
                                    {t("cleanup.apps.selfTag")}
                                  </Tag>
                                )}
                                {app.officialUninstall && (
                                  <Tag tone="warn">
                                    {t("cleanup.apps.officialTag")}
                                  </Tag>
                                )}
                                {app.sensitive && (
                                  <Tag tone="warn">
                                    {t("cleanup.apps.sensitiveTag")}
                                  </Tag>
                                )}
                                {app.protected && (
                                  <Tag tone="warn">
                                    {t("cleanup.apps.protectedTag")}
                                  </Tag>
                                )}
                                {app.sameBundleCopies.length > 0 && (
                                  <Tag tone="warn">
                                    {t("cleanup.apps.multiCopyTag", {
                                      n: app.sameBundleCopies.length + 1,
                                    })}
                                  </Tag>
                                )}
                              </div>
                              <div
                                className="truncate font-mono text-[11px] text-text-muted"
                                title={app.path}
                              >
                                {app.bundleId ?? "—"} · {app.path}
                              </div>
                              <div className="text-[11px] text-text-secondary">
                                {t(appSourceKey(app.source), app.source)}
                                {app.signer ? ` · ${app.signer}` : ""}
                              </div>
                            </div>
                            <div className="flex-none text-right">
                              <div className="text-xs font-medium tabular-nums">
                                {app.size.sizeKnown
                                  ? formatBytes(app.size.allocatedBytes)
                                  : "—"}
                              </div>
                              <div className="text-[11px] text-text-muted">
                                {app.lastUsedMs
                                  ? (relativeTime(app.lastUsedMs, locale) ??
                                    "—")
                                  : t("cleanup.unknown")}
                              </div>
                            </div>
                          </button>
                        </li>
                      );
                    })}
                  </ul>
                )}
                <p className="mt-2 text-[11px] text-text-muted">
                  {t("cleanup.apps.footnote")}
                </p>
              </>
            )}
          </div>
        </div>
      </div>

      {assocAppId && (
        <aside
          aria-label={t("cleanup.apps.inspectorTitle")}
          className="flex w-[400px] max-w-[46vw] flex-none flex-col overflow-hidden border-l border-border bg-card"
        >
          <div className="flex items-start gap-2 border-b border-border px-4 pb-3 pt-4">
            <div className="min-w-0 flex-1">
              <h2 className="truncate text-[15px] font-semibold">
                {inspectorApp?.name ?? t("cleanup.apps.inspectorTitle")}
              </h2>
              <div className="truncate font-mono text-[11px] text-text-muted">
                {inspectorApp?.bundleId ?? ""}
              </div>
            </div>
            <IconButton
              label={t("cleanup.close")}
              icon={X}
              onClick={() => {
                useCleanupR3.setState({
                  assocAppId: null,
                  assoc: null,
                  assocError: null,
                });
              }}
            />
          </div>
          <div className="min-h-0 flex-1 overflow-y-auto px-4 py-3">
            {assocError && (
              <Notice tone="bad">
                {localizeBackendText(assocError, locale)}
              </Notice>
            )}
            {assocLoading && !assoc && (
              <div className="flex items-center gap-2 py-6 text-xs text-text-secondary">
                <span className="spinner" aria-hidden="true" />
                {t("cleanup.apps.assocScanning")}
              </div>
            )}
            {assoc && inspectorApp && (
              <div className="flex flex-col gap-3">
                <div className="flex items-start gap-3">
                  <AppIcon app={inspectorApp} size={44} />
                  <div className="min-w-0 flex-1 text-xs text-text-secondary">
                    <div>
                      {inspectorApp.version
                        ? `v${inspectorApp.version}`
                        : t("cleanup.unknown")}
                      {inspectorApp.buildVersion
                        ? ` (${inspectorApp.buildVersion})`
                        : ""}
                    </div>
                    <div
                      className="truncate font-mono text-[11px]"
                      title={inspectorApp.path}
                    >
                      {inspectorApp.path}
                    </div>
                    <div>
                      {t("cleanup.apps.lastUsed")}:{" "}
                      {inspectorApp.lastUsedMs
                        ? relativeTime(inspectorApp.lastUsedMs, locale)
                        : t("cleanup.unknown")}
                    </div>
                  </div>
                  <div className="flex-none text-right">
                    <div className="text-xs font-semibold tabular-nums">
                      {inspectorApp.size.sizeKnown
                        ? formatBytes(inspectorApp.size.allocatedBytes)
                        : "—"}
                    </div>
                    <div className="text-[11px] text-text-muted">
                      {t("cleanup.apps.appSize")}
                    </div>
                  </div>
                </div>

                <div className="rounded-md bg-card-secondary px-3 py-2 text-[11px] text-text-secondary">
                  <div>
                    {t("cleanup.apps.identity", {
                      source: t(
                        appSourceKey(inspectorApp.source),
                        inspectorApp.source
                      ),
                      signer: inspectorApp.signer ?? t("cleanup.unknown"),
                    })}
                  </div>
                  <div>
                    {t("cleanup.apps.signature", {
                      state:
                        inspectorApp.signed === true
                          ? t("cleanup.apps.signed")
                          : inspectorApp.signed === false
                            ? t("cleanup.apps.unsigned")
                            : t("cleanup.unknown"),
                      team: inspectorApp.teamId ?? t("cleanup.unknown"),
                    })}
                  </div>
                  {inspectorApp.hasMasReceipt && (
                    <div>{t("cleanup.apps.masReceipt")}</div>
                  )}
                </div>

                {inspectorApp.officialReasons.length > 0 && (
                  <Notice tone="warn">
                    <div className="flex items-center gap-1.5 font-medium">
                      <AlertTriangle className="size-3.5" aria-hidden="true" />
                      {t("cleanup.apps.officialTitle")}
                    </div>
                    <ul className="mt-1 list-disc pl-4 text-[11px]">
                      {inspectorApp.officialReasons.map((r) => (
                        <li key={r}>{t(officialReasonKey(r), r)}</li>
                      ))}
                    </ul>
                  </Notice>
                )}

                {inspectorApp.sensitive && (
                  <Notice tone="warn">{t("cleanup.apps.sensitiveWarn")}</Notice>
                )}

                {inspectorApp.sameBundleCopies.length > 0 && (
                  <Notice tone="warn">
                    {t("cleanup.apps.multiCopyWarn", {
                      n: inspectorApp.sameBundleCopies.length,
                    })}
                  </Notice>
                )}

                {assoc.scan.appRunning && (
                  <Notice
                    tone="warn"
                    action={
                      <Button
                        kind="default"
                        onClick={() => {
                          void scanAssociations(assoc.app.id);
                        }}
                      >
                        {t("cleanup.apps.recheck")}
                      </Button>
                    }
                  >
                    {t("cleanup.apps.runningBlock")}
                  </Notice>
                )}

                <div>
                  <div className="mb-1 text-[12px] font-semibold">
                    {t("cleanup.apps.uninstallMode")}
                  </div>
                  <Segmented
                    label={t("cleanup.apps.uninstallMode")}
                    value={appMode}
                    options={modeOptions}
                    onChange={(m) => setAppMode(m)}
                  />
                  <p className="mt-1 text-[11px] text-text-muted">
                    {t(`cleanup.apps.modeDesc.${appMode}`)}
                  </p>
                </div>

                <div className="rounded-lg border border-border">
                  <div className="border-b border-border px-3 py-2">
                    <label
                      className={cn(
                        "flex items-start gap-2",
                        canBundle ? "cursor-pointer" : "opacity-80"
                      )}
                    >
                      <input
                        type="checkbox"
                        className="mt-0.5 size-4 accent-[var(--color-accent)]"
                        checked={bundleSelected && canBundle}
                        disabled={!canBundle}
                        onChange={(e) => setBundleSelected(e.target.checked)}
                      />
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-1.5 text-[13px] font-semibold">
                          {t("cleanup.apps.bundleTitle")}
                          <Tag tone="neutral">
                            {t("cleanup.apps.bundleTag")}
                          </Tag>
                        </div>
                        <div
                          className="truncate font-mono text-[11px] text-text-muted"
                          title={inspectorApp.path}
                        >
                          {inspectorApp.path}
                        </div>
                        {bundleBlockedReason && (
                          <div className="mt-0.5 text-[11px] text-warning">
                            {bundleBlockedReason === "official_uninstaller" ||
                            bundleBlockedReason === "running" ||
                            bundleBlockedReason === "app_running_unknown" ||
                            bundleBlockedReason === "incomplete_bundle"
                              ? t(
                                  `cleanup.apps.bundleBlock.${bundleBlockedReason}`
                                )
                              : t(
                                  appBlockedKey(bundleBlockedReason),
                                  bundleBlockedReason
                                )}
                          </div>
                        )}
                      </div>
                      <span className="flex-none text-xs tabular-nums text-text-secondary">
                        {inspectorApp.size.sizeKnown
                          ? formatBytes(inspectorApp.size.allocatedBytes)
                          : "—"}
                      </span>
                    </label>
                    <div className="mt-1.5 flex items-center gap-2 pl-6">
                      <Button
                        kind="ghost"
                        className="h-6 px-1.5 text-[11px]"
                        onClick={() => reveal(inspectorApp.path)}
                      >
                        {t("cleanup.apps.reveal")}
                      </Button>
                      <Button
                        kind="ghost"
                        className="h-6 px-1.5 text-[11px]"
                        onClick={() => {
                          void cleanupR3Api
                            .openPath(inspectorApp.path)
                            .catch(() =>
                              toast("error", t("cleanup.large.openFailed"))
                            );
                        }}
                      >
                        {t("cleanup.apps.openApp")}
                      </Button>
                    </div>
                  </div>

                  <div className="border-b border-border px-3 py-2">
                    <div className="flex items-center justify-between">
                      <div className="text-[13px] font-semibold">
                        {t("cleanup.apps.associatedFiles")}
                      </div>
                      <Button
                        kind="ghost"
                        className="h-6 px-1.5"
                        busy={assocLoading}
                        onClick={() => void scanAssociations(assoc.app.id)}
                      >
                        {t("cleanup.apps.rescanAssoc")}
                      </Button>
                    </div>
                    {assoc.scan.warnings.length > 0 && (
                      <div className="mt-1.5 flex flex-col gap-1">
                        {assoc.scan.warnings.map((w, i) => (
                          <div key={i} className="text-[11px] text-warning">
                            {localizeBackendText(w, locale)}
                          </div>
                        ))}
                      </div>
                    )}
                    {!assoc.scan.groupClaimsComplete && (
                      <div className="mt-1.5 text-[11px] text-warning">
                        {t("cleanup.apps.claimsIncomplete")}
                      </div>
                    )}
                  </div>
                  {assoc.scan.items.length === 0 ? (
                    <p className="px-3 py-3 text-xs text-text-secondary">
                      {t("cleanup.apps.noAssociations")}
                    </p>
                  ) : (
                    <ul className="max-h-[46vh] divide-y divide-border overflow-y-auto">
                      {assoc.scan.items.map(renderAssocItem)}
                    </ul>
                  )}
                </div>
              </div>
            )}
          </div>
          {assoc && inspectorApp && (
            <div className="border-t border-border px-4 py-3">
              {planError && (
                <div className="mb-2">
                  <Notice tone="bad">
                    {t(`cleanup.error.${planError.code}`, "") ||
                      localizeBackendText(planError.message, locale)}
                    {t(`cleanup.error.${planError.code}`, "") &&
                    planError.message ? (
                      <div className="text-[11px] opacity-80">
                        {localizeBackendText(planError.message, locale)}
                      </div>
                    ) : null}
                  </Notice>
                </div>
              )}
              <div className="mb-2 flex items-center justify-between text-xs text-text-secondary">
                <span>
                  {t("cleanup.apps.selectionSummary", {
                    n: selectedCount,
                    size: formatBytes(bundleBytes + selectedRelatedBytes),
                  })}
                </span>
                <span>{t("cleanup.apps.notFreedYet")}</span>
              </div>
              <Button
                kind={bundleSelected ? "danger" : "primary"}
                className="w-full"
                busy={planBusy}
                disabled={selectedCount === 0 || assocLoading || appsStale}
                onClick={() => void createAppPlan()}
              >
                {bundleSelected ? (
                  <>
                    <CheckCircle2 className="size-3.5" />
                    {t("cleanup.apps.uninstallButton", { n: selectedCount })}
                  </>
                ) : (
                  <>
                    <ShieldCheck className="size-3.5" />
                    {t("cleanup.apps.cleanRelatedButton", { n: selectedCount })}
                  </>
                )}
              </Button>
              <p className="mt-1.5 text-[11px] text-text-muted">
                {bundleSelected
                  ? t("cleanup.apps.uninstallHint")
                  : t("cleanup.apps.cleanRelatedHint")}
              </p>
            </div>
          )}
        </aside>
      )}
    </div>
  );
}

export default AppsPage;
