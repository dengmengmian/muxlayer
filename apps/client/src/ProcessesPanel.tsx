import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { api } from "./api";
import type { Dict } from "./copy";
import type { DesktopCopy } from "./desktopCopy";
import { errorText, formatBytes, formatTime } from "./format";
import type { ProcessSnapshot, ProcessView } from "./types";
import { Badge, Card, Modal } from "./ui";

type Notify = (message: string, tone?: "ok" | "warn" | "danger") => void;

/** All visible local processes with an explicit, confirmed terminate action. */
export function ProcessesPanel(props: { ui: DesktopCopy; dict: Dict; notify: Notify }) {
  const { ui, dict, notify } = props;
  const copy = ui.network.connections;
  const [snapshot, setSnapshot] = useState<ProcessSnapshot | null>(null);
  const [search, setSearch] = useState("");
  const [error, setError] = useState<unknown>(null);
  const [busy, setBusy] = useState(false);
  const [confirm, setConfirm] = useState<ProcessView | null>(null);
  const [sortKey, setSortKey] = useState<"cpu" | "memory">("memory");
  const [sortDir, setSortDir] = useState<"desc" | "asc">("desc");
  const refreshing = useRef(false);

  const refresh = useCallback(async () => {
    if (refreshing.current) return;
    refreshing.current = true;
    try {
      setSnapshot(await api.systemProcesses());
      setError(null);
    } catch (next) {
      setError(next);
    } finally {
      refreshing.current = false;
    }
  }, []);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => void refresh(), 1000);
    return () => window.clearInterval(timer);
  }, [refresh]);

  const toggleSort = (key: "cpu" | "memory") => {
    if (sortKey === key) {
      setSortDir((current) => (current === "desc" ? "asc" : "desc"));
    } else {
      setSortKey(key);
      setSortDir("desc");
    }
  };

  const filtered = useMemo(() => {
    const processes = snapshot?.processes ?? [];
    const needle = search.trim().toLowerCase();
    if (!needle) return processes;
    return processes.filter((process) =>
      [
        String(process.pid),
        process.name,
        process.user,
        process.status,
        process.command,
      ].some((value) => value.toLowerCase().includes(needle)),
    );
  }, [snapshot, search]);

  const sorted = useMemo(() => {
    const processes = filtered.slice();
    processes.sort((left, right) => {
      const primary =
        sortKey === "cpu"
          ? left.cpu_percent - right.cpu_percent
          : left.memory_bytes - right.memory_bytes;
      if (primary !== 0) {
        return sortDir === "desc" ? -primary : primary;
      }
      const secondary =
        sortKey === "cpu"
          ? right.memory_bytes - left.memory_bytes
          : right.cpu_percent - left.cpu_percent;
      if (secondary !== 0) return secondary;
      return left.pid - right.pid;
    });
    return processes;
  }, [filtered, sortKey, sortDir]);

  const kill = async (process: ProcessView, force: boolean) => {
    setBusy(true);
    try {
      const result = await api.systemKillProcess(process.pid, force);
      notify(`${result.detail} (${process.name})`, "ok");
      setConfirm(null);
      await refresh();
    } catch (next) {
      setError(next);
      notify(errorText(next, dict), "danger");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Card title={copy.processesTitle} subtitle={copy.processesLead}>
      {error !== null && <p className="hint danger-text">{errorText(error, dict)}</p>}
      <div className="connection-toolbar">
        <input
          className="inline-input search"
          value={search}
          onChange={(event) => setSearch(event.target.value)}
          placeholder={copy.processesSearch}
          aria-label={copy.processesSearch}
        />
        <span className="hint">
          {copy.processesCount} {sorted.length}
          {snapshot ? ` / ${snapshot.total}` : ""}
        </span>
        <Badge tone="ok">{copy.processesLive}</Badge>
        {snapshot && (
          <span className="hint">
            {copy.processesUpdated} {formatTime(snapshot.sampled_at_ms)}
          </span>
        )}
        <span className="toolbar-spacer" />
        <button
          type="button"
          className="button secondary small"
          disabled={busy}
          onClick={() => void refresh()}
        >
          {ui.common.refresh}
        </button>
      </div>

      {!snapshot ? (
        <p className="hint">{copy.processesLoading}</p>
      ) : sorted.length === 0 ? (
        <p className="hint">{copy.processesEmpty}</p>
      ) : (
        <div className="connection-scroll">
          <div className="connection-row process-row process-header">
            <span className="hint">{copy.processesPid}</span>
            <span className="hint">{copy.processesName}</span>
            <span className="hint">{copy.processesUser}</span>
            <span className="hint">{copy.processesStatus}</span>
            <button
              type="button"
              className={sortKey === "cpu" ? "process-sort active" : "process-sort"}
              title={copy.processesSortCpu}
              onClick={() => toggleSort("cpu")}
            >
              {copy.processesCpu} {sortKey === "cpu" ? (sortDir === "desc" ? "↓" : "↑") : "↕"}
            </button>
            <button
              type="button"
              className={sortKey === "memory" ? "process-sort active" : "process-sort"}
              title={copy.processesSortMemory}
              onClick={() => toggleSort("memory")}
            >
              {copy.processesMemory} {sortKey === "memory" ? (sortDir === "desc" ? "↓" : "↑") : "↕"}
            </button>
            <span className="hint">{copy.actions}</span>
          </div>
          <ul className="connection-list">
            {sorted.map((process) => (
              <li key={process.pid} className="connection-row process-row">
                <span className="mono">{process.pid}</span>
                <span className="conn-target" title={process.command}>
                  <strong className="process-name">{process.name}</strong>
                  <span className="conn-protocol">{process.command}</span>
                </span>
                <span className="hint mono">{process.user}</span>
                <span className="hint mono">{process.status}</span>
                <span className="conn-traffic">{process.cpu_percent.toFixed(1)}%</span>
                <span className="conn-traffic">{formatBytes(process.memory_bytes)}</span>
                <span className="conn-actions">
                  {process.is_self ? (
                    <Badge tone="idle">{copy.processesSelf}</Badge>
                  ) : process.killable ? (
                    <button
                      type="button"
                      className="button secondary small danger-text"
                      disabled={busy}
                      onClick={() => setConfirm(process)}
                    >
                      {copy.processesKill}
                    </button>
                  ) : (
                    <Badge tone="idle">{copy.processesProtected}</Badge>
                  )}
                </span>
              </li>
            ))}
          </ul>
        </div>
      )}

      {snapshot && (
        <details className="page-more">
          <summary>{copy.processesLimitations}</summary>
          <ul className="hint">
            {snapshot.limitations.map((line) => (
              <li key={line}>{line}</li>
            ))}
            <li>
              {formatTime(snapshot.sampled_at_ms)} · {copy.processesCount} {snapshot.total}
            </li>
          </ul>
        </details>
      )}

      {confirm && (
        <Modal
          title={copy.processesKillTitle}
          onClose={() => setConfirm(null)}
          closeLabel={ui.common.close}
          footer={
            <>
              <button
                type="button"
                className="button ghost"
                onClick={() => setConfirm(null)}
              >
                {ui.common.cancel}
              </button>
              <button
                type="button"
                className="button secondary danger-text"
                disabled={busy}
                onClick={() => void kill(confirm, false)}
              >
                {copy.processesKillTerm}
              </button>
              <button
                type="button"
                className="button primary danger-text"
                disabled={busy}
                onClick={() => void kill(confirm, true)}
              >
                {copy.processesKillForce}
              </button>
            </>
          }
        >
          <p className="hint">{copy.processesKillBody}</p>
          <p className="mono">
            {confirm.pid} · {confirm.name} · {confirm.user}
          </p>
          <p className="hint mono">{confirm.command}</p>
        </Modal>
      )}
    </Card>
  );
}
