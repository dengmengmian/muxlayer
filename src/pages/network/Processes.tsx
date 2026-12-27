import { useEffect, useMemo, useState } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import { ChevronDown, ChevronUp, Search } from "lucide-react";
import {
  Button,
  Dialog,
  Inspector,
  InspectorSection,
  LoadFailed,
  Loading,
  Notice,
  Segmented,
  Tag,
} from "@/components/ui";
import { useFiles } from "@/lib/files";
import { networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import type {
  ProcessTrafficDelta,
  ProcessView,
  TerminateResult,
} from "@/types/network";
import {
  AppIcon,
  Empty,
  formatBytes,
  formatDuration,
  formatRate,
  formatTime,
  KeyValue,
  useLocalize,
  useResource,
  useSubmit,
} from "./shared";

const loadProcesses = () => networkApi.processesView();

type Tab = "all" | "apps" | "tree";
type SortKey =
  | "name"
  | "pid"
  | "user"
  | "cpu"
  | "memory"
  | "network"
  | "connections";

interface ProcessRow {
  proc: ProcessView;
  traffic?: ProcessTrafficDelta;
  conns: number;
  appKey?: string;
  appLabel?: string;
  rateUp: number;
  rateDown: number;
  depth?: number;
}

interface AppRow {
  identityKey: string;
  label: string;
  count: number;
  cpu: number;
  memory: number;
  rateUp: number;
  rateDown: number;
  totalUp: number;
  totalDown: number;
  conns: number;
  pids: number[];
}

function appDisplayLabel(
  appKey?: string,
  appLabel?: string,
  fallback = ""
): string {
  if (appLabel) return appLabel;
  if (!appKey) return fallback;
  const value = appKey.split(":").slice(1).join(":");
  if (!value) return fallback;
  const last = value.split(".").pop();
  return last || value;
}

export function Processes() {
  const { t } = useI18n();
  const localize = useLocalize();
  const navigate = useNavigate();
  const { reveal } = useFiles();
  const res = useResource(loadProcesses, 3000);
  const submit = useSubmit();
  const [searchParams, setSearchParams] = useSearchParams();
  const pid = searchParams.get("pid");
  const app = searchParams.get("app");
  const [tab, setTab] = useState<Tab>("all");
  const [query, setQuery] = useState(() => searchParams.get("q") ?? "");
  const [networkOnly, setNetworkOnly] = useState(false);
  const [sort, setSort] = useState<{ key: SortKey; dir: "asc" | "desc" }>({
    key: "cpu",
    dir: "desc",
  });
  const [selectedPid, setSelectedPid] = useState<number | null>(null);
  const [selectedAppKey, setSelectedAppKey] = useState<string | null>(null);
  const PROCESS_WINDOW_STEP = 200;
  const [visibleProcessLimit, setVisibleProcessLimit] =
    useState(PROCESS_WINDOW_STEP);
  useEffect(() => {
    setVisibleProcessLimit(PROCESS_WINDOW_STEP);
  }, [tab, query, networkOnly]);
  const [target, setTarget] = useState<ProcessView | null>(null);
  const [signal, setSignal] = useState<"term" | "kill">("term");
  const [result, setResult] = useState<TerminateResult | null>(null);

  const trafficByPid = useMemo(() => {
    const map = new Map<number, ProcessTrafficDelta>();
    for (const item of res.data?.traffic ?? []) map.set(item.pid, item);
    return map;
  }, [res.data]);

  const allRows = useMemo<ProcessRow[]>(() => {
    const current = res.data;
    if (!current) return [];
    return current.inventory.processes.map((proc) => {
      const traffic = trafficByPid.get(proc.pid);
      return {
        proc,
        traffic,
        conns: Number(current.connection_counts[String(proc.pid)] ?? 0),
        appKey: current.app_keys[String(proc.pid)],
        appLabel: current.app_labels[String(proc.pid)],
        rateUp: traffic?.upload_bytes_per_sec ?? 0,
        rateDown: traffic?.download_bytes_per_sec ?? 0,
      };
    });
  }, [res.data, trafficByPid]);

  const matches = (row: ProcessRow, text: string) => {
    if (!text) return true;
    return [
      row.proc.name,
      row.proc.user,
      String(row.proc.pid),
      row.proc.executable,
      row.proc.command_redacted,
      row.appKey,
      row.appLabel,
    ].some((part) => part && String(part).toLowerCase().includes(text));
  };

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return allRows.filter((row) => {
      if (pid !== null && String(row.proc.pid) !== pid) return false;
      if (app !== null && row.appKey !== app) return false;
      if (networkOnly && !(row.traffic || row.conns > 0)) return false;
      return matches(row, q);
    });
  }, [allRows, networkOnly, query, pid, app]);

  const sortedRows = useMemo(() => {
    const compare = (left: ProcessRow, right: ProcessRow): number => {
      switch (sort.key) {
        case "name":
          return left.proc.name
            .toLowerCase()
            .localeCompare(right.proc.name.toLowerCase());
        case "pid":
          return left.proc.pid - right.proc.pid;
        case "user":
          return left.proc.user.localeCompare(right.proc.user);
        case "cpu":
          return left.proc.cpu_percent - right.proc.cpu_percent;
        case "memory":
          return left.proc.memory_bytes - right.proc.memory_bytes;
        case "network":
          return left.rateUp + left.rateDown - (right.rateUp + right.rateDown);
        case "connections":
          return left.conns - right.conns;
      }
    };
    const rows = [...filtered].sort(compare);
    if (sort.dir === "desc") rows.reverse();
    return rows;
  }, [filtered, sort]);

  const treeRows = useMemo(() => {
    const byPid = new Map<number, ProcessRow>();
    for (const row of sortedRows) byPid.set(row.proc.pid, row);
    const children = new Map<number, ProcessRow[]>();
    const roots: ProcessRow[] = [];
    const order = new Map(
      sortedRows.map((row, index) => [row.proc.pid, index])
    );
    for (const row of sortedRows) {
      const parent = row.proc.ppid;
      if (parent !== row.proc.pid && byPid.has(parent)) {
        const list = children.get(parent) ?? [];
        list.push(row);
        children.set(parent, list);
      } else {
        roots.push(row);
      }
    }
    const sortChildren = (list: ProcessRow[]) =>
      list.sort(
        (a, b) => (order.get(a.proc.pid) ?? 0) - (order.get(b.proc.pid) ?? 0)
      );
    sortChildren(roots);
    for (const list of children.values()) sortChildren(list);
    const out: ProcessRow[] = [];
    const visited = new Set<number>();
    const visit = (row: ProcessRow, depth: number) => {
      if (visited.has(row.proc.pid)) return;
      visited.add(row.proc.pid);
      out.push({ ...row, depth });
      for (const child of children.get(row.proc.pid) ?? [])
        visit(child, depth + 1);
    };
    for (const root of roots) visit(root, 0);
    for (const row of sortedRows) visit(row, 0);
    return out;
  }, [sortedRows]);

  const appRows = useMemo<AppRow[]>(() => {
    const map = new Map<string, AppRow>();
    for (const row of filtered) {
      const identityKey = row.appKey ?? `name:${row.proc.name}`;
      const existing = map.get(identityKey);
      const baseLabel = appDisplayLabel(
        row.appKey,
        row.appLabel,
        row.proc.name
      );
      const label = row.appKey
        ? baseLabel
        : `${baseLabel} · ${t("net.processes.unattributed")}`;
      if (existing) {
        existing.count += 1;
        existing.cpu += row.proc.cpu_percent;
        existing.memory += row.proc.memory_bytes;
        existing.rateUp += row.rateUp;
        existing.rateDown += row.rateDown;
        existing.totalUp += row.traffic?.upload_total ?? 0;
        existing.totalDown += row.traffic?.download_total ?? 0;
        existing.conns += row.conns;
        existing.pids.push(row.proc.pid);
      } else {
        map.set(identityKey, {
          identityKey,
          label,
          count: 1,
          cpu: row.proc.cpu_percent,
          memory: row.proc.memory_bytes,
          rateUp: row.rateUp,
          rateDown: row.rateDown,
          totalUp: row.traffic?.upload_total ?? 0,
          totalDown: row.traffic?.download_total ?? 0,
          conns: row.conns,
          pids: [row.proc.pid],
        });
      }
    }
    return [...map.values()].sort((left, right) => {
      const leftScore =
        left.cpu * 10 + left.rateUp + left.rateDown + left.conns;
      const rightScore =
        right.cpu * 10 + right.rateUp + right.rateDown + right.conns;
      return rightScore - leftScore;
    });
  }, [filtered, t]);

  if (res.loading && !res.data) return <Loading />;
  if (!res.data)
    return (
      <LoadFailed
        title={t("net.load_failed")}
        message={res.error ?? ""}
        busy={res.busy}
        onRetry={() => void res.refresh()}
      />
    );
  const data = res.data;
  const selectedProcess = selectedPid
    ? (allRows.find((row) => row.proc.pid === selectedPid) ?? null)
    : null;
  const selectedApp = selectedAppKey
    ? (appRows.find((row) => row.identityKey === selectedAppKey) ?? null)
    : null;

  const confirmTerminate = async () => {
    if (!target) return;
    const ok = await submit.run(async () => {
      const outcome = await networkApi.terminateProcess({
        pid: target.pid,
        expected_started_at: target.started_at_text,
        expected_executable: target.executable,
        signal,
      });
      setResult(outcome);
    });
    if (ok) {
      setTarget(null);
      void res.refreshSilent();
    }
  };

  const openTerminate = (proc: ProcessView, nextSignal: "term" | "kill") => {
    setSignal(nextSignal);
    setTarget(proc);
  };

  const sortHeader = (key: SortKey, label: string) => {
    const active = sort.key === key;
    return (
      <button
        type="button"
        className="inline-flex items-center gap-0.5 font-medium hover:text-text-primary"
        onClick={() =>
          setSort((current) =>
            current.key === key
              ? { key, dir: current.dir === "asc" ? "desc" : "asc" }
              : {
                  key,
                  dir:
                    key === "name" || key === "user" || key === "pid"
                      ? "asc"
                      : "desc",
                }
          )
        }
      >
        {label}
        {active &&
          (sort.dir === "asc" ? (
            <ChevronUp className="h-3 w-3" />
          ) : (
            <ChevronDown className="h-3 w-3" />
          ))}
      </button>
    );
  };

  const processTable = (rows: ProcessRow[], tree = false) => {
    const visibleRows = rows.slice(0, visibleProcessLimit);
    return (
      <>
        <table className="w-full min-w-[780px] border-collapse text-left text-xs">
          <thead className="sticky top-0 z-[1] bg-card shadow-hairline">
            <tr className="text-text-secondary">
              <th className="px-2.5 py-1.5">
                {sortHeader("name", t("net.processes.name"))}
              </th>
              <th className="px-2 py-1.5">
                {sortHeader("pid", t("net.processes.pid"))}
              </th>
              <th className="px-2 py-1.5">
                {sortHeader("user", t("net.processes.user"))}
              </th>
              <th className="px-2 py-1.5 text-right">
                {sortHeader("cpu", t("net.processes.cpu"))}
              </th>
              <th className="px-2 py-1.5 text-right">
                {sortHeader("memory", t("net.processes.memory"))}
              </th>
              <th className="px-2 py-1.5 text-right">
                {sortHeader("network", t("net.processes.network"))}
              </th>
              <th className="px-2 py-1.5 text-right">
                {sortHeader("connections", t("net.processes.connections"))}
              </th>
              <th className="px-2 py-1.5 text-right" />
            </tr>
          </thead>
          <tbody>
            {visibleRows.map((row) => {
              const proc = row.proc;
              return (
                <tr
                  key={proc.pid}
                  className={`cursor-pointer border-t border-border hover:bg-hover ${
                    selectedPid === proc.pid ? "bg-selected" : ""
                  }`}
                  onClick={() => {
                    setSelectedPid(proc.pid);
                    setSelectedAppKey(null);
                  }}
                >
                  <td className="max-w-[250px] px-2.5 py-1">
                    <div
                      className="flex items-center gap-1.5"
                      style={
                        tree
                          ? { paddingLeft: (row.depth ?? 0) * 14 }
                          : undefined
                      }
                    >
                      {row.appKey && (
                        <AppIcon
                          identityKey={row.appKey}
                          label={row.appLabel ?? proc.name}
                          size={16}
                        />
                      )}
                      <span
                        className="truncate font-medium"
                        title={proc.executable}
                      >
                        {proc.name}
                      </span>
                      {!proc.killable && (
                        <Tag>{t("net.processes.protected_short")}</Tag>
                      )}
                      {proc.is_self && <Tag>{t("net.processes.self")}</Tag>}
                      {!row.appKey && row.conns > 0 && (
                        <Tag>{t("net.processes.unattributed")}</Tag>
                      )}
                    </div>
                  </td>
                  <td className="px-2 py-1 font-mono text-[11px] text-text-secondary">
                    {proc.pid}
                  </td>
                  <td className="max-w-[90px] truncate px-2 py-1 text-text-secondary">
                    {proc.user}
                  </td>
                  <td className="px-2 py-1 text-right tabular-nums">
                    {proc.cpu_percent.toFixed(1)}%
                  </td>
                  <td className="px-2 py-1 text-right tabular-nums text-text-secondary">
                    {formatBytes(proc.memory_bytes)}
                  </td>
                  <td className="px-2 py-1 text-right whitespace-nowrap tabular-nums text-text-secondary">
                    {row.rateUp || row.rateDown
                      ? `↑ ${formatRate(row.rateUp)} ↓ ${formatRate(row.rateDown)}`
                      : "—"}
                  </td>
                  <td className="px-2 py-1 text-right tabular-nums">
                    {row.conns > 0 ? row.conns : "—"}
                  </td>
                  <td
                    className="px-2 py-1 text-right whitespace-nowrap"
                    onClick={(event) => event.stopPropagation()}
                  >
                    <Button
                      kind="ghost"
                      onClick={() => openTerminate(proc, "term")}
                    >
                      {t("net.processes.terminate")}
                    </Button>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
        {rows.length > visibleRows.length && (
          <div className="flex justify-center py-2">
            <Button
              onClick={() =>
                setVisibleProcessLimit((limit) => limit + PROCESS_WINDOW_STEP)
              }
            >
              {t("net.list.show_more", {
                shown: visibleRows.length,
                total: rows.length,
              })}
            </Button>
          </div>
        )}
      </>
    );
  };

  return (
    <div className="flex min-h-0 flex-1 gap-0">
      <div className="flex min-h-0 min-w-0 flex-1 flex-col gap-2.5">
        {res.error && <Notice tone="warn">{res.error}</Notice>}
        {result && (
          <Notice
            tone={result.exited ? "live" : "warn"}
            action={
              <Button kind="ghost" onClick={() => setResult(null)}>
                {t("net.close")}
              </Button>
            }
          >
            {localize(result.detail)} · PID {result.pid} · {result.waited_ms} ms
          </Notice>
        )}
        {(pid !== null || app !== null) && (
          <div className="flex items-center gap-2 text-xs">
            <span className="truncate rounded-md bg-selected px-2 py-1.5">
              {app ?? `PID ${pid}`}
            </span>
            <Button
              kind="ghost"
              onClick={() => {
                setSearchParams({}, { replace: true });
                setSelectedPid(null);
                setSelectedAppKey(null);
              }}
            >
              {t("net.filter.clear")}
            </Button>
          </div>
        )}
        <div className="flex flex-wrap items-center gap-2">
          <Segmented
            label={t("net.tab.processes")}
            value={tab}
            options={[
              ["all", t("net.processes.tab.all")],
              ["apps", t("net.processes.tab.apps")],
              ["tree", t("net.processes.tab.tree")],
            ]}
            onChange={(next) => {
              setTab(next);
              setSelectedPid(null);
              setSelectedAppKey(null);
            }}
          />
          <div className="relative">
            <Search className="pointer-events-none absolute left-2 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-text-muted" />
            <input
              aria-label={t("net.search")}
              className="form-input h-8 w-[230px] py-1 pl-7! text-xs"
              placeholder={t("net.processes.search")}
              value={query}
              onChange={(event) => setQuery(event.target.value)}
            />
          </div>
          <label className="flex items-center gap-1.5 text-xs text-text-secondary">
            <input
              type="checkbox"
              checked={networkOnly}
              onChange={(event) => setNetworkOnly(event.target.checked)}
            />
            {t("net.processes.network_only")}
          </label>
          <span className="text-xs text-text-muted">
            {t("net.processes.summary", {
              total: data.inventory.total,
              shown: sortedRows.length,
            })}
            {" · "}
            {formatTime(data.sampled_at_ms)}
          </span>
          <span className="flex-1" />
          <Button
            kind="ghost"
            busy={submit.busy}
            onClick={() =>
              void submit
                .run(() => networkApi.observeNow(), t("net.refresh"))
                .then(() => res.refreshSilent())
            }
          >
            {t("net.refresh")}
          </Button>
        </div>
        {tab === "tree" && (
          <span className="text-[11px] text-text-muted">
            {t("net.processes.tree_hint")} · {t("net.processes.sort_hint")}
          </span>
        )}
        <div className="surface-panel surface-scroll flex min-h-0 flex-1 flex-col overflow-auto">
          {tab === "all" &&
            (sortedRows.length === 0 ? (
              <Empty>{t("net.processes.empty")}</Empty>
            ) : (
              processTable(sortedRows)
            ))}
          {tab === "tree" &&
            (treeRows.length === 0 ? (
              <Empty>{t("net.processes.empty")}</Empty>
            ) : (
              processTable(treeRows, true)
            ))}
          {tab === "apps" &&
            (appRows.length === 0 ? (
              <Empty>{t("net.processes.empty")}</Empty>
            ) : (
              <table className="w-full min-w-[720px] border-collapse text-left text-xs">
                <thead className="sticky top-0 z-[1] bg-card shadow-hairline">
                  <tr className="text-text-secondary">
                    <th className="px-3 py-1.5 font-medium">
                      {t("net.connections.app")}
                    </th>
                    <th className="px-2 py-1.5 text-right font-medium">
                      {t("net.processes.proc_count")}
                    </th>
                    <th className="px-2 py-1.5 text-right font-medium">
                      {t("net.processes.cpu")}
                    </th>
                    <th className="px-2 py-1.5 text-right font-medium">
                      {t("net.processes.memory")}
                    </th>
                    <th className="px-2 py-1.5 text-right font-medium">
                      {t("net.processes.network")}
                    </th>
                    <th className="px-2 py-1.5 text-right font-medium">
                      {t("net.processes.connections")}
                    </th>
                  </tr>
                </thead>
                <tbody>
                  {appRows.map((app) => (
                    <tr
                      key={app.identityKey}
                      className={`cursor-pointer border-t border-border hover:bg-hover ${
                        selectedAppKey === app.identityKey ? "bg-selected" : ""
                      }`}
                      onClick={() => {
                        setSelectedAppKey(app.identityKey);
                        setSelectedPid(null);
                      }}
                    >
                      <td className="max-w-[300px] px-3 py-1.5">
                        <div className="flex items-center gap-2">
                          <AppIcon
                            identityKey={
                              app.identityKey.startsWith("name:")
                                ? undefined
                                : app.identityKey
                            }
                            label={app.label}
                            size={20}
                          />
                          <div className="min-w-0">
                            <div className="truncate font-medium">
                              {app.label}
                            </div>
                            <div className="truncate font-mono text-[10px] text-text-muted">
                              {app.identityKey}
                            </div>
                          </div>
                        </div>
                      </td>
                      <td className="px-2 py-1.5 text-right tabular-nums">
                        {app.count}
                      </td>
                      <td className="px-2 py-1.5 text-right tabular-nums">
                        {app.cpu.toFixed(1)}%
                      </td>
                      <td className="px-2 py-1.5 text-right tabular-nums text-text-secondary">
                        {formatBytes(app.memory)}
                      </td>
                      <td className="px-2 py-1.5 text-right whitespace-nowrap tabular-nums text-text-secondary">
                        ↑ {formatRate(app.rateUp)} ↓ {formatRate(app.rateDown)}
                      </td>
                      <td className="px-2 py-1.5 text-right tabular-nums">
                        {app.conns > 0 ? app.conns : "—"}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            ))}
        </div>
        <div className="flex flex-col gap-0.5 text-[11px] text-text-muted">
          <span>{t("net.processes.redacted_note")}</span>
          {data.limitations.length > 0 && (
            <details>
              <summary className="cursor-pointer">
                {t("net.limitations")} ({data.limitations.length})
              </summary>
              <ul className="mt-0.5 flex flex-col gap-0.5">
                {data.limitations.map((item, index) => (
                  <li key={index}>· {localize(item)}</li>
                ))}
              </ul>
            </details>
          )}
        </div>
      </div>

      {selectedProcess && (
        <Inspector
          title={t("net.processes.detail")}
          subtitle={`${selectedProcess.proc.name} · PID ${selectedProcess.proc.pid}`}
          onClose={() => setSelectedPid(null)}
        >
          <InspectorSection title={t("net.processes.name")}>
            <div className="flex items-center gap-2.5">
              {selectedProcess.appKey && (
                <AppIcon
                  identityKey={selectedProcess.appKey}
                  label={selectedProcess.appLabel ?? selectedProcess.proc.name}
                  size={32}
                />
              )}
              <div className="min-w-0 flex-1">
                <div className="truncate font-medium">
                  {selectedProcess.proc.name}
                </div>
                <div className="text-xs text-text-secondary">
                  PID {selectedProcess.proc.pid} · {selectedProcess.proc.user} (
                  {selectedProcess.proc.uid})
                </div>
              </div>
              {!selectedProcess.proc.killable && (
                <Tag>{t("net.processes.protected_short")}</Tag>
              )}
            </div>
            <KeyValue label={t("net.processes.ppid")} mono>
              {selectedProcess.proc.ppid}
            </KeyValue>
            <KeyValue label={t("net.processes.status")}>
              {selectedProcess.proc.status}
            </KeyValue>
            <KeyValue label={t("net.processes.cpu")}>
              {selectedProcess.proc.cpu_percent.toFixed(1)}%
            </KeyValue>
            <KeyValue label={t("net.processes.memory")}>
              {formatBytes(selectedProcess.proc.memory_bytes)}
            </KeyValue>
            <KeyValue label={t("net.processes.started")}>
              {selectedProcess.proc.started_at_text}
            </KeyValue>
            <KeyValue label={t("net.processes.elapsed")}>
              {formatDuration(selectedProcess.proc.elapsed_seconds * 1000)}
            </KeyValue>
          </InspectorSection>
          <InspectorSection title={t("net.processes.path")}>
            <div className="font-mono text-[11px] text-text-secondary [overflow-wrap:anywhere]">
              {selectedProcess.proc.executable || "—"}
            </div>
            <div className="font-mono text-[11px] text-text-muted [overflow-wrap:anywhere]">
              {selectedProcess.proc.command_redacted}
            </div>
            {selectedProcess.appKey && (
              <KeyValue label={t("net.apps.identity")} mono>
                {selectedProcess.appKey}
              </KeyValue>
            )}
          </InspectorSection>
          <InspectorSection title={t("net.processes.network")}>
            <KeyValue label={t("net.connections.bytes")}>
              ↑ {formatRate(selectedProcess.rateUp)} (
              {formatBytes(selectedProcess.traffic?.upload_total ?? 0)}) · ↓{" "}
              {formatRate(selectedProcess.rateDown)} (
              {formatBytes(selectedProcess.traffic?.download_total ?? 0)})
            </KeyValue>
            <KeyValue label={t("net.processes.connections")}>
              {selectedProcess.conns}
            </KeyValue>
          </InspectorSection>
          <InspectorSection title={t("net.actions")}>
            <div className="flex flex-wrap gap-2">
              <Button
                onClick={() => openTerminate(selectedProcess.proc, "term")}
              >
                {t("net.processes.signal_term")}
              </Button>
              <Button
                kind="danger"
                onClick={() => openTerminate(selectedProcess.proc, "kill")}
              >
                {t("net.processes.signal_kill")}
              </Button>
            </div>
            <div className="flex flex-wrap gap-2">
              {selectedProcess.proc.executable.startsWith("/") && (
                <Button
                  kind="ghost"
                  onClick={() => void reveal(selectedProcess.proc.executable)}
                >
                  {t("net.processes.reveal")}
                </Button>
              )}
              <Button
                kind="ghost"
                onClick={() =>
                  navigate(
                    `/network/apps?${selectedProcess.appKey ? "app" : "q"}=${encodeURIComponent(
                      selectedProcess.appKey ??
                        selectedProcess.appLabel ??
                        selectedProcess.proc.name
                    )}`
                  )
                }
              >
                {t("net.processes.view_policy")}
              </Button>
              <Button
                kind="ghost"
                onClick={() =>
                  navigate(
                    `/network/connections?pid=${selectedProcess.proc.pid}`
                  )
                }
              >
                {t("net.processes.view_connections")}
              </Button>
            </div>
          </InspectorSection>
        </Inspector>
      )}

      {selectedApp && (
        <Inspector
          title={selectedApp.label}
          subtitle={selectedApp.identityKey}
          onClose={() => setSelectedAppKey(null)}
        >
          <InspectorSection title={t("net.processes.tab.apps")}>
            <div className="flex items-center gap-2.5">
              <AppIcon
                identityKey={
                  selectedApp.identityKey.startsWith("name:")
                    ? undefined
                    : selectedApp.identityKey
                }
                label={selectedApp.label}
                size={32}
              />
              <div className="min-w-0 flex-1">
                <div className="truncate font-medium">{selectedApp.label}</div>
                <div className="font-mono text-[11px] text-text-muted">
                  {selectedApp.identityKey}
                </div>
              </div>
            </div>
            <KeyValue label={t("net.processes.proc_count")}>
              {selectedApp.count}
            </KeyValue>
            <KeyValue label={t("net.processes.cpu")}>
              {selectedApp.cpu.toFixed(1)}%
            </KeyValue>
            <KeyValue label={t("net.processes.memory")}>
              {formatBytes(selectedApp.memory)}
            </KeyValue>
            <KeyValue label={t("net.processes.network")}>
              ↑ {formatRate(selectedApp.rateUp)} · ↓{" "}
              {formatRate(selectedApp.rateDown)}
            </KeyValue>
            <KeyValue label={t("net.connections.bytes")}>
              ↑ {formatBytes(selectedApp.totalUp)} · ↓{" "}
              {formatBytes(selectedApp.totalDown)}
            </KeyValue>
            <KeyValue label={t("net.processes.connections")}>
              {selectedApp.conns}
            </KeyValue>
            <KeyValue label={t("net.processes.pid")} mono>
              {selectedApp.pids.join(", ")}
            </KeyValue>
            <div className="flex flex-wrap gap-2 pt-1">
              <Button
                onClick={() =>
                  navigate(
                    `/network/apps?app=${encodeURIComponent(selectedApp.identityKey)}`
                  )
                }
              >
                {t("net.processes.view_policy")}
              </Button>
              <Button
                kind="ghost"
                onClick={() => {
                  setQuery(selectedApp.label);
                  setTab("all");
                }}
              >
                {t("net.processes.tab.all")}
              </Button>
            </div>
          </InspectorSection>
        </Inspector>
      )}

      <Dialog
        open={target !== null}
        title={t("net.processes.confirm_title", {
          name: target?.name ?? "",
          pid: target?.pid ?? "",
        })}
        onClose={() => !submit.busy && setTarget(null)}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setTarget(null)}>{t("net.cancel")}</Button>
            <Button
              kind="danger-solid"
              busy={submit.busy}
              disabled={target ? !target.killable : true}
              onClick={() => void confirmTerminate()}
            >
              {t("net.processes.confirm_action")}
            </Button>
          </>
        }
      >
        {target && (
          <>
            <p className="text-xs text-text-secondary">
              {t("net.processes.confirm_body")}
            </p>
            <div className="flex flex-col gap-2">
              {(
                [
                  [
                    "term",
                    t("net.processes.signal_term"),
                    t("net.processes.term_desc"),
                  ],
                  [
                    "kill",
                    t("net.processes.signal_kill"),
                    t("net.processes.kill_desc"),
                  ],
                ] as const
              ).map(([value, label, desc]) => (
                <label
                  key={value}
                  className="flex items-start gap-2 rounded-md border border-border px-3 py-2 text-[13px]"
                >
                  <input
                    type="radio"
                    name="signal"
                    checked={signal === value}
                    onChange={() => setSignal(value)}
                  />
                  <span>
                    <span className="block font-medium">{label}</span>
                    <span className="block text-xs text-text-secondary">
                      {desc}
                    </span>
                  </span>
                </label>
              ))}
            </div>
            {!target.killable && (
              <Notice tone="bad">
                {t("net.processes.protected", {
                  reason: localize(target.protected_reason ?? "—"),
                })}
              </Notice>
            )}
            <div className="font-mono text-[11px] text-text-muted [overflow-wrap:anywhere]">
              {target.executable}
            </div>
          </>
        )}
      </Dialog>
    </div>
  );
}
