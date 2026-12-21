import { useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import {
  Button,
  Dialog,
  LoadFailed,
  Loading,
  Notice,
  Segmented,
  Tag,
} from "@/components/ui";
import { networkApi } from "@/lib/networkApi";
import { useI18n } from "@/lib/i18n";
import type {
  ProcessTrafficDelta,
  ProcessView,
  TerminateResult,
} from "@/types/network";
import {
  Empty,
  formatBytes,
  formatRate,
  formatTime,
  Panel,
  useResource,
  useSubmit,
} from "./shared";

const loadProcesses = () => networkApi.processesView();

export function Processes() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const res = useResource(loadProcesses, 3000);
  const submit = useSubmit();
  const [filter, setFilter] = useState<"network" | "all">("network");
  const [query, setQuery] = useState("");
  const [target, setTarget] = useState<ProcessView | null>(null);
  const [signal, setSignal] = useState<"term" | "kill">("term");
  const [result, setResult] = useState<TerminateResult | null>(null);

  const trafficByPid = useMemo(() => {
    const map = new Map<number, ProcessTrafficDelta>();
    for (const item of res.data?.traffic ?? []) map.set(item.pid, item);
    return map;
  }, [res.data]);

  const rows = useMemo(() => {
    const current = res.data;
    if (!current) return [];
    const q = query.trim().toLowerCase();
    return current.inventory.processes.filter((proc) => {
      const traffic = trafficByPid.get(proc.pid);
      const conns = Number(current.connection_counts[String(proc.pid)] ?? 0);
      if (filter === "network" && !traffic && conns === 0) return false;
      if (!q) return true;
      return [
        proc.name,
        proc.user,
        String(proc.pid),
        proc.executable,
        proc.command_redacted,
      ].some((part) => part.toLowerCase().includes(q));
    });
  }, [res.data, filter, query, trafficByPid]);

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
    }, t("net.processes.terminate"));
    if (ok) {
      setTarget(null);
      void res.refreshSilent();
    }
  };

  return (
    <div className="flex flex-col gap-4">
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
          {result.detail} · PID {result.pid} · {result.waited_ms} ms
        </Notice>
      )}
      <Panel
        title={t("net.tab.processes")}
        hint={`${data.inventory.total} total · ${data.inventory.processes.length} visible · ${formatTime(data.sampled_at_ms)}`}
        actions={
          <>
            <Segmented
              label={t("net.processes.all")}
              value={filter}
              options={[
                ["network", t("net.processes.filter_network")],
                ["all", t("net.processes.all")],
              ]}
              onChange={setFilter}
            />
            <input
              aria-label={t("net.search")}
              className="form-input h-8 w-[200px] py-1"
              placeholder={t("net.connections.filter_placeholder")}
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
          </>
        }
      >
        {rows.length === 0 ? (
          <Empty>{t("net.empty")}</Empty>
        ) : (
          <div className="surface-scroll max-h-[calc(100vh-290px)] rounded-md border border-border">
            <table className="w-full min-w-[760px] border-collapse text-left text-[13px]">
              <thead className="sticky top-0 z-[1] bg-card shadow-hairline">
                <tr className="text-xs text-text-secondary">
                  <th className="px-2.5 py-2 font-medium">
                    {t("net.processes.name")}
                  </th>
                  <th className="px-2.5 py-2 font-medium">
                    {t("net.processes.pid")}
                  </th>
                  <th className="px-2.5 py-2 font-medium">
                    {t("net.processes.user")}
                  </th>
                  <th className="px-2.5 py-2 font-medium">
                    {t("net.processes.cpu")}
                  </th>
                  <th className="px-2.5 py-2 font-medium">
                    {t("net.processes.memory")}
                  </th>
                  <th className="px-2.5 py-2 font-medium">
                    {t("net.processes.network")}
                  </th>
                  <th className="px-2.5 py-2 font-medium">
                    {t("net.processes.connections")}
                  </th>
                  <th className="px-2.5 py-2 font-medium" />
                </tr>
              </thead>
              <tbody>
                {rows.map((proc) => {
                  const traffic = trafficByPid.get(proc.pid);
                  const conns = Number(
                    data.connection_counts[String(proc.pid)] ?? 0
                  );
                  const appKey = data.app_keys[String(proc.pid)];
                  return (
                    <tr
                      key={proc.pid}
                      className="border-t border-border align-top hover:bg-hover"
                    >
                      <td className="max-w-[240px] px-2.5 py-1.5">
                        <div className="flex items-center gap-1.5">
                          <span className="truncate font-medium">
                            {proc.name}
                          </span>
                          {proc.is_self && <Tag>{t("net.processes.self")}</Tag>}
                        </div>
                        <div
                          className="truncate font-mono text-[11px] text-text-muted"
                          title={proc.command_redacted}
                        >
                          {proc.command_redacted}
                        </div>
                        {appKey && (
                          <div className="truncate font-mono text-[11px] text-text-muted">
                            {appKey}
                          </div>
                        )}
                      </td>
                      <td className="px-2.5 py-1.5 font-mono text-xs">
                        {proc.pid}
                      </td>
                      <td className="px-2.5 py-1.5 text-xs text-text-secondary">
                        {proc.user}
                      </td>
                      <td className="px-2.5 py-1.5 text-xs">
                        {proc.cpu_percent.toFixed(1)}%
                      </td>
                      <td className="px-2.5 py-1.5 text-xs text-text-secondary">
                        {formatBytes(proc.memory_bytes)}
                      </td>
                      <td className="px-2.5 py-1.5 text-xs">
                        {traffic ? (
                          <span>
                            ↑{formatRate(traffic.upload_bytes_per_sec)} ↓
                            {formatRate(traffic.download_bytes_per_sec)}
                            <span className="block text-text-muted">
                              Σ ↑{formatBytes(traffic.upload_total)} ↓
                              {formatBytes(traffic.download_total)}
                            </span>
                          </span>
                        ) : (
                          <span className="text-text-muted">—</span>
                        )}
                      </td>
                      <td className="px-2.5 py-1.5 text-xs">{conns || "—"}</td>
                      <td className="whitespace-nowrap px-2.5 py-1.5 text-right">
                        {conns > 0 && (
                          <Button
                            kind="ghost"
                            onClick={() =>
                              navigate(
                                `/network/connections?q=${encodeURIComponent(proc.name)}`
                              )
                            }
                          >
                            {t("net.processes.view_connections")}
                          </Button>
                        )}
                        <Button
                          kind="ghost"
                          onClick={() => {
                            setSignal("term");
                            setTarget(proc);
                          }}
                        >
                          {t("net.processes.terminate")}
                        </Button>
                      </td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        )}
        {data.limitations.length > 0 && (
          <ul className="flex flex-col gap-1 text-xs text-text-muted">
            {data.limitations.map((item, index) => (
              <li key={index}>· {item}</li>
            ))}
          </ul>
        )}
      </Panel>

      <Dialog
        open={target !== null}
        title={t("net.processes.confirm_title", {
          name: target?.name ?? "",
          pid: target?.pid ?? 0,
        })}
        onClose={() => !submit.busy && setTarget(null)}
        locked={submit.busy}
        footer={
          <>
            <Button onClick={() => setTarget(null)}>{t("net.cancel")}</Button>
            <Button
              kind="danger-solid"
              busy={submit.busy}
              disabled={!target?.killable}
              onClick={() => void confirmTerminate()}
            >
              {t("net.processes.terminate")}
            </Button>
          </>
        }
      >
        {target && (
          <>
            <p className="text-text-secondary">
              {t("net.processes.confirm_body")}
            </p>
            <div className="rounded-lg bg-card-secondary p-2 font-mono text-[11px] [overflow-wrap:anywhere]">
              <div>PID {target.pid}</div>
              <div>{target.executable || "—"}</div>
              <div>started: {target.started_at_text}</div>
            </div>
            {!target.killable && (
              <Notice tone="bad">
                {t("net.processes.protected", {
                  reason: target.protected_reason ?? t("net.unknown"),
                })}
              </Notice>
            )}
            <Segmented
              label={t("net.processes.terminate")}
              value={signal}
              options={[
                ["term", "SIGTERM"],
                ["kill", t("net.processes.force_terminate")],
              ]}
              onChange={setSignal}
            />
          </>
        )}
      </Dialog>
    </div>
  );
}
