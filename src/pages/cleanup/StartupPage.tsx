import { useEffect, useMemo, useState } from "react";
import {
  AlertTriangle,
  CheckCircle2,
  ExternalLink,
  RefreshCw,
  Rocket,
  Search,
  Settings2,
  XCircle,
} from "lucide-react";
import { Button, Notice, Tag, type Tone } from "@/components/ui";
import { toast } from "@/components/common/Toast";
import { cleanupApi } from "@/lib/cleanupApi";
import { formatDateTime, localizeBackendText } from "@/lib/cleanupFormat";
import {
  capabilityStatusKey,
  startupAttentionKey,
  startupKindKey,
  startupStateKey,
} from "@/lib/cleanupR3Format";
import { useI18n } from "@/lib/i18n";
import { useCleanupR3 } from "@/store/cleanupR3";
import type { StartupItem } from "@/types/cleanupR3";

type Filter =
  | "all"
  | "attention"
  | "user_agents"
  | "global"
  | "daemons"
  | "app"
  | "system";

function stateTone(state: string): Tone {
  switch (state) {
    case "running":
      return "live";
    case "loaded_not_running":
      return "wait";
    case "enabled":
      return "live";
    case "orphan":
      return "bad";
    case "target_missing":
    case "invalid":
    case "disabled":
      return "warn";
    default:
      return "neutral";
  }
}

function matches(item: StartupItem, filter: Filter, query: string): boolean {
  if (filter === "attention" && !item.attention) return false;
  if (filter === "user_agents" && item.kind !== "user_launch_agent")
    return false;
  if (
    filter === "global" &&
    !(
      item.kind === "global_launch_agent" || item.kind === "system_launch_agent"
    )
  )
    return false;
  if (
    filter === "daemons" &&
    !(item.kind === "system_launch_daemon" || item.kind === "privileged_helper")
  )
    return false;
  if (
    filter === "app" &&
    !(item.domain === "app" || item.kind === "app_component")
  )
    return false;
  if (filter === "system" && !item.isSystem) return false;
  const q = query.trim().toLowerCase();
  if (!q) return true;
  return (
    item.name.toLowerCase().includes(q) ||
    (item.label ?? "").toLowerCase().includes(q) ||
    item.path.toLowerCase().includes(q) ||
    (item.program ?? "").toLowerCase().includes(q) ||
    (item.associatedApp ?? "").toLowerCase().includes(q) ||
    (item.bundleId ?? "").toLowerCase().includes(q)
  );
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

  useEffect(() => {
    void load();
  }, [load]);

  const scan = view?.scan ?? null;
  const items = useMemo(() => {
    if (!scan) return [];
    return scan.items.filter((i) => {
      if (i.isSystem && !showSystem && filter !== "system") return false;
      return matches(i, filter, query);
    });
  }, [scan, filter, query, showSystem]);

  const reveal = (path: string) => {
    void cleanupApi
      .revealInFinder(path)
      .catch(() => toast("error", t("cleanup.smart.revealFailed")));
  };

  const renderItem = (item: StartupItem) => {
    const open = expanded === item.id;
    return (
      <li key={item.id} className="px-3 py-2.5">
        <div className="flex items-start gap-2">
          <div className="mt-0.5 flex-none">
            {item.attention ? (
              <AlertTriangle
                className="size-4 text-warning"
                aria-label={t("cleanup.startup.attention")}
              />
            ) : item.state === "running" || item.state === "enabled" ? (
              <CheckCircle2
                className="size-4 text-text-secondary"
                aria-hidden="true"
              />
            ) : (
              <XCircle className="size-4 text-text-muted" aria-hidden="true" />
            )}
          </div>
          <div className="min-w-0 flex-1">
            <div className="flex flex-wrap items-center gap-1.5">
              <span
                className="truncate text-[13px] font-semibold"
                title={item.name}
              >
                {item.name}
              </span>
              <Tag tone="neutral">
                {t(startupKindKey(item.kind), item.kind)}
              </Tag>
              <Tag tone={stateTone(item.state)}>
                {t(startupStateKey(item.state), item.state)}
                {item.runningPid ? ` · PID ${item.runningPid}` : ""}
              </Tag>
              {item.isSystem && (
                <Tag tone="neutral">{t("cleanup.startup.appleSystem")}</Tag>
              )}
              {!item.statusKnown && !item.attention && (
                <Tag tone="neutral">{t("cleanup.startup.statusUnknown")}</Tag>
              )}
              {item.runAtLoad === true && (
                <Tag tone="neutral">{t("cleanup.startup.runAtLoad")}</Tag>
              )}
              {item.keepAlive === true && (
                <Tag tone="neutral">{t("cleanup.startup.keepAlive")}</Tag>
              )}
            </div>
            <div
              className="truncate font-mono text-[11px] text-text-muted"
              title={item.path}
            >
              {item.path}
            </div>
            {item.program && (
              <div
                className="truncate font-mono text-[11px] text-text-secondary"
                title={item.program}
              >
                {t("cleanup.startup.program", { path: item.program })}
              </div>
            )}
            <div className="mt-0.5 flex flex-wrap items-center gap-x-2 text-[11px] text-text-secondary">
              {item.associatedApp && (
                <span title={item.associatedApp}>
                  {t("cleanup.startup.associatedApp", {
                    app:
                      item.associatedApp.split("/").pop() ?? item.associatedApp,
                  })}
                </span>
              )}
              {item.bundleId && (
                <span className="font-mono">{item.bundleId}</span>
              )}
              {item.signer && (
                <span>
                  {t("cleanup.startup.signer", { signer: item.signer })}
                </span>
              )}
              {item.teamId && <span className="font-mono">{item.teamId}</span>}
              {item.btmStatus && (
                <span>
                  {t("cleanup.startup.btmStatus", { status: item.btmStatus })}
                </span>
              )}
            </div>
            {item.attentionReasons.length > 0 && (
              <div className="mt-1 flex flex-wrap gap-1">
                {item.attentionReasons.map((r) => (
                  <Tag key={r} tone="warn">
                    {t(startupAttentionKey(r), r)}
                  </Tag>
                ))}
              </div>
            )}
            {open && (
              <div className="mt-1.5 rounded-md bg-card-secondary px-2.5 py-1.5 text-[11px] text-text-secondary">
                <div>
                  {t("cleanup.startup.capability", {
                    value: t(
                      `cleanup.startup.capTag.${item.capability}`,
                      item.capability
                    ),
                  })}
                </div>
                {item.appInstalled !== null && (
                  <div>
                    {item.appInstalled
                      ? t("cleanup.startup.hostInstalled")
                      : t("cleanup.startup.hostMissing")}
                  </div>
                )}
                {item.notes.map((n, i) => (
                  <div key={i} className="mt-0.5">
                    · {localizeBackendText(n, locale)}
                  </div>
                ))}
              </div>
            )}
          </div>
          <div className="flex flex-none flex-col items-end gap-1">
            <div className="flex items-center gap-0.5">
              {item.actionHint === "open_login_items_settings" ? (
                <Button
                  kind="ghost"
                  className="h-6 px-1.5"
                  onClick={() => void openLoginSettings()}
                >
                  <Settings2 className="size-3.5" />
                  {t("cleanup.startup.openSettings")}
                </Button>
              ) : (
                <Button
                  kind="ghost"
                  className="h-6 px-1.5"
                  title={t("cleanup.apps.reveal")}
                  aria-label={t("cleanup.startup.revealConfig")}
                  onClick={() => reveal(item.path)}
                >
                  <ExternalLink className="size-3.5" />
                </Button>
              )}
              {item.associatedApp && (
                <Button
                  kind="ghost"
                  className="h-6 px-1.5"
                  title={t("cleanup.startup.revealApp")}
                  onClick={() => reveal(item.associatedApp!)}
                >
                  {t("cleanup.startup.app")}
                </Button>
              )}
              <Button
                kind="ghost"
                className="h-6 px-1.5"
                onClick={() => setExpanded(open ? null : item.id)}
              >
                {open ? t("cleanup.smart.hide") : t("cleanup.smart.details")}
              </Button>
            </div>
          </div>
        </div>
      </li>
    );
  };

  return (
    <div className="min-h-0 flex-1 overflow-y-auto px-5">
      <div className="mx-auto max-w-[1320px] pb-8 pt-4">
        <div className="flex flex-wrap items-start justify-between gap-2">
          <div>
            <h2 className="text-[17px] font-semibold">
              {t("cleanup.startup.title")}
            </h2>
            <p className="mt-0.5 text-xs text-text-secondary">
              {t("cleanup.startup.subtitle")}
            </p>
          </div>
          <div className="flex gap-2">
            <Button kind="default" onClick={() => void openLoginSettings()}>
              <Settings2 className="size-3.5" />
              {t("cleanup.startup.openSettingsButton")}
            </Button>
            <Button kind="primary" busy={loading} onClick={() => void load()}>
              <RefreshCw className="size-3.5" />
              {t("cleanup.startup.rescan")}
            </Button>
          </div>
        </div>

        <div className="mt-3">
          <Notice tone="neutral">{t("cleanup.startup.readonlyNotice")}</Notice>
        </div>
        {view?.loginItemsGuidanceOnly && (
          <div className="mt-2">
            <Notice tone="warn">
              {t("cleanup.startup.loginItemsGuidance")}
            </Notice>
          </div>
        )}
        {error && (
          <div className="mt-3">
            <Notice tone="bad">{localizeBackendText(error, locale)}</Notice>
          </div>
        )}
        {loading && !scan && (
          <div className="mt-6 flex items-center gap-2 rounded-lg border border-border bg-card px-4 py-6 text-sm text-text-secondary">
            <span className="spinner" aria-hidden="true" />
            {t("cleanup.startup.scanning")}
          </div>
        )}

        {scan && (
          <>
            {scan.warnings.length > 0 && (
              <div className="mt-3 flex flex-col gap-2">
                {scan.warnings.map((w, i) => (
                  <Notice key={i} tone="warn">
                    {localizeBackendText(w, locale)}
                  </Notice>
                ))}
              </div>
            )}
            <div className="mt-3 grid grid-cols-2 gap-2 sm:grid-cols-3 lg:grid-cols-6">
              {[
                [t("cleanup.startup.statTotal"), scan.counts.total],
                [t("cleanup.startup.statRunning"), scan.counts.running],
                [t("cleanup.startup.statLoaded"), scan.counts.loadedNotRunning],
                [t("cleanup.startup.statNotLoaded"), scan.counts.notLoaded],
                [t("cleanup.startup.statAttention"), scan.counts.attention],
                [t("cleanup.startup.statSystem"), scan.counts.systemItems],
              ].map(([label, value]) => (
                <div
                  key={String(label)}
                  className="rounded-lg border border-border bg-card px-3 py-2"
                >
                  <div className="text-xs text-text-secondary">{label}</div>
                  <div className="text-lg font-semibold tabular-nums">
                    {value}
                  </div>
                </div>
              ))}
            </div>

            <div className="mt-3 flex flex-wrap items-center gap-2">
              <div className="relative flex min-w-[200px] flex-1 items-center">
                <Search
                  className="pointer-events-none absolute left-2.5 size-3.5 text-text-muted"
                  aria-hidden="true"
                />
                <input
                  type="search"
                  value={query}
                  onChange={(e) => setQuery(e.target.value)}
                  placeholder={t("cleanup.startup.searchPlaceholder")}
                  aria-label={t("cleanup.startup.searchPlaceholder")}
                  className="h-8 w-full rounded-md border border-border bg-card pl-8 pr-2 text-[13px] outline-none focus-visible:outline-2 focus-visible:outline-accent"
                />
              </div>
              <select
                aria-label={t("cleanup.startup.filterLabel")}
                value={filter}
                onChange={(e) => setFilter(e.target.value as Filter)}
                className="h-8 rounded-md border border-border bg-card px-2 text-[13px]"
              >
                <option value="all">{t("cleanup.startup.filter.all")}</option>
                <option value="attention">
                  {t("cleanup.startup.filter.attention")}
                </option>
                <option value="user_agents">
                  {t("cleanup.startup.filter.userAgents")}
                </option>
                <option value="global">
                  {t("cleanup.startup.filter.globalAgents")}
                </option>
                <option value="daemons">
                  {t("cleanup.startup.filter.daemons")}
                </option>
                <option value="app">
                  {t("cleanup.startup.filter.appComponents")}
                </option>
                <option value="system">
                  {t("cleanup.startup.filter.system")}
                </option>
              </select>
              <label className="flex cursor-pointer items-center gap-1.5 text-xs text-text-secondary">
                <input
                  type="checkbox"
                  className="size-4 accent-[var(--color-accent)]"
                  checked={showSystem}
                  onChange={(e) => setShowSystem(e.target.checked)}
                />
                {t("cleanup.startup.showSystem", {
                  n: scan.counts.systemItems,
                })}
              </label>
            </div>

            {scan.counts.running === 0 &&
              scan.counts.enabledLoginItems === 0 &&
              scan.guiStatusKnown && (
                <p className="mt-2 text-[11px] text-text-muted">
                  {t("cleanup.startup.noRunningHint")}
                </p>
              )}

            {items.length === 0 ? (
              <div className="mt-4 flex flex-col items-center gap-1.5 rounded-lg border border-border bg-card px-6 py-10 text-center">
                <Rocket className="size-5 text-text-muted" aria-hidden="true" />
                <h3 className="text-sm font-semibold">
                  {t("cleanup.startup.emptyTitle")}
                </h3>
                <p className="text-xs text-text-secondary">
                  {scan.counts.total === 0
                    ? t("cleanup.startup.emptyDesc")
                    : t("cleanup.startup.noMatch")}
                </p>
              </div>
            ) : (
              <ul className="mt-3 divide-y divide-border overflow-hidden rounded-lg border border-border bg-card">
                {items.map(renderItem)}
              </ul>
            )}

            <div className="mt-5">
              <h3 className="text-[14px] font-semibold">
                {t("cleanup.startup.capMatrixTitle")}
              </h3>
              <p className="mt-0.5 text-xs text-text-secondary">
                {t("cleanup.startup.capMatrixDesc")}
              </p>
              <div className="mt-2 overflow-hidden rounded-lg border border-border bg-card">
                <table className="w-full text-left text-[12px]">
                  <thead className="bg-card-secondary text-text-secondary">
                    <tr>
                      <th className="px-3 py-1.5 font-medium">
                        {t("cleanup.startup.capColCapability")}
                      </th>
                      <th className="px-3 py-1.5 font-medium">
                        {t("cleanup.startup.capColApplies")}
                      </th>
                      <th className="px-3 py-1.5 font-medium">
                        {t("cleanup.startup.capColStatus")}
                      </th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-border">
                    {scan.capabilities.map((row) => (
                      <tr key={row.capability}>
                        <td className="px-3 py-1.5 align-top">
                          {t(row.descriptionKey, row.capability)}
                        </td>
                        <td className="px-3 py-1.5 align-top font-mono text-[11px] text-text-muted">
                          {row.appliesTo.join(", ")}
                        </td>
                        <td className="px-3 py-1.5 align-top">
                          <Tag
                            tone={
                              row.status === "supported"
                                ? "live"
                                : row.status === "unsupported"
                                  ? "bad"
                                  : row.status ===
                                        "requires_additional_privilege" ||
                                      row.status === "requires_system_settings"
                                    ? "warn"
                                    : "neutral"
                            }
                          >
                            {t(capabilityStatusKey(row.status), row.status)}
                          </Tag>
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            </div>
            <p className="mt-3 text-[11px] text-text-muted">
              {t("cleanup.startup.footnote", {
                time: formatDateTime(scan.scannedAtMs, locale),
                version: scan.osVersion ?? t("cleanup.unknown"),
              })}
            </p>
          </>
        )}
      </div>
    </div>
  );
}

export default StartupPage;
