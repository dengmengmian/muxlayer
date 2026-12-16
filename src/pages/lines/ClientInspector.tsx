import { useCallback, useEffect, useState } from "react";
import { Copy, Trash2 } from "lucide-react";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { useNavigate } from "react-router-dom";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import {
  Button,
  Dot,
  IconButton,
  Inspector,
  InspectorSection,
  Notice,
  useConfirm,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { isConnected, lineProtocolOf, type Client } from "@/store/clients";
import { useGatewayStatus } from "@/store/global";
import type {
  ClientChangeRequest,
  HistoryEntry,
  RunningProcess,
} from "@/lib/bindings";
import type { LineGroup } from "./model";
import { ClientChangeDialog } from "./ClientChangeDialog";
import { CLIENT_FILES } from "./clientFiles";
import { ClientTestDialog } from "./ClientTestDialog";
import { useLineText } from "./useLineText";

export interface ClientDetailProps {
  client: Client;
  group: LineGroup | undefined;
  now: number;
  onOpenLine: (protocol: string) => void;
}

export function ClientInspector({
  onClose,
  ...props
}: ClientDetailProps & { onClose: () => void }) {
  const { t } = useI18n();
  return (
    <Inspector
      title={props.client.entry.display_name}
      subtitle={t(`client.state.${props.client.status.state}`)}
      onClose={onClose}
    >
      <ClientDetail {...props} />
    </Inspector>
  );
}

export function ClientDetail({
  client,
  group,
  now,
  onOpenLine,
}: ClientDetailProps) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const { lineName } = useLineText();
  const { entry, status } = client;
  const [change, setChange] = useState<ClientChangeRequest | null>(null);
  const [isTesting, setTesting] = useState(false);
  const [isLegacy, setLegacy] = useState(false);
  const [processes, setProcesses] = useState<RunningProcess[] | null>(null);
  const [confirm, confirmDialog] = useConfirm();
  const protocol = lineProtocolOf(entry);
  const name = entry.display_name;
  const gateway = useGatewayStatus((state) => state.value);

  const readProcesses = useCallback(async () => {
    try {
      setProcesses(await api.detectClientRunning(entry.id));
    } catch {
      setProcesses(null);
    }
  }, [entry.id]);
  useEffect(() => {
    void readProcesses();
  }, [readProcesses]);

  const connect = () =>
    setChange({
      kind: "connect",
      client: entry.id,
      legacy_deepseek: entry.id === "codex" ? isLegacy : null,
    });
  const quit = (running: RunningProcess[]) =>
    confirm({
      title: t("client.kill_title", { name, n: running.length }),
      body: t("client.kill_body"),
      confirmLabel: t("client.kill_run"),
      danger: true,
      run: async () => {
        for (const process of running) {
          await api.killClientProcess(entry.id, process.pid);
        }
        await readProcesses();
        toast("success", t("client.killed"));
      },
    });

  const isOn = isConnected(status);
  const isStale = isOn && status.state !== "connected";
  return (
    <>
      <div className="flex flex-col gap-3 px-5 pb-3.5">
        <StateNotice client={client} />
        {entry.protocol === "gemini" && (
          <div className="flex flex-col gap-1 text-xs text-text-muted">
            <p>{t("client.gemini_note")}</p>
            <p>{t("client.gemini_trust")}</p>
          </div>
        )}
      </div>
      <InspectorSection
        title={t("client.connection_title")}
        action={<FileActions id={entry.id} />}
      >
        <Row label={t("client.config_files")}>
          {entry.config_files.map((file) => (
            <div key={file.path} className="text-right">
              <code className="break-all text-xs">{file.path}</code>
              {!file.exists && (
                <span className="ml-2 text-xs text-text-muted">
                  {t("client.file_missing")}
                </span>
              )}
            </div>
          ))}
        </Row>
        <Row label={t("client.target")}>
          <code className="break-all text-xs">{status.base_url ?? "—"}</code>
        </Row>
        <Row label={t("client.gateway")}>
          <span className="inline-flex flex-wrap items-center justify-end gap-2">
            <Dot tone={gateway?.running ? "live" : "neutral"} />
            <span>
              {gateway?.running
                ? t("gw.running")
                : gateway
                  ? t("gw.stopped")
                  : t("gw.unknown")}
            </span>
            <button
              type="button"
              className="link"
              onClick={() => navigate("/gateway")}
            >
              {t("client.manage")}
            </button>
          </span>
        </Row>
        <div className="pt-2">
          <Facts client={client} processes={processes} now={now} />
        </div>
      </InspectorSection>
      <div className="flex flex-col gap-2 px-5 pb-3.5">
        <div className="flex flex-wrap gap-2">
          {isOn && (
            <Button
              onClick={() =>
                setChange({ kind: "switch_to_official", client: entry.id })
              }
            >
              {t("client.official")}
            </Button>
          )}
          <Button
            kind={isOn && !isStale ? "default" : "primary"}
            disabled={
              entry.connect_support !== "supported" ||
              status.state === "unreadable"
            }
            onClick={connect}
          >
            {t(
              isOn
                ? isStale
                  ? "client.rewrite"
                  : "client.reapply"
                : "client.connect"
            )}
          </Button>
          {isOn && (
            <Button onClick={() => setTesting(true)}>{t("client.test")}</Button>
          )}
          {processes && processes.length > 0 && (
            <Button onClick={() => quit(processes)}>{t("client.kill")}</Button>
          )}
          {entry.id === "codex" && isOn && <RestartCodex />}
        </div>
        {entry.id === "codex" && (
          <label className="flex items-center gap-2 text-text-secondary">
            <input
              type="checkbox"
              checked={isLegacy}
              onChange={(event) => setLegacy(event.target.checked)}
            />
            {t("client.legacy")}
          </label>
        )}
      </div>
      <InspectorSection title={t("client.related")}>
        <Row
          label={t("client.default_line", {
            line: lineName(protocol),
          })}
        >
          <button
            type="button"
            className="link"
            onClick={() => onOpenLine(protocol)}
          >
            {t("client.edit_line")}
          </button>
        </Row>
        <Row label={t("client.extensions")}>
          <span className="flex flex-wrap justify-end gap-3">
            {entry.supports_mcp && (
              <button
                type="button"
                className="link"
                onClick={() => navigate("/extensions/mcp")}
              >
                {t("ext.mcp")}
              </button>
            )}
            <button
              type="button"
              className="link"
              onClick={() => navigate("/extensions/skills")}
            >
              {t("ext.skills")}
            </button>
            <button
              type="button"
              className="link"
              onClick={() => navigate("/extensions/instructions")}
            >
              {t("ext.instructions")}
            </button>
          </span>
        </Row>
        <Row label={t("client.sessions")}>
          <button
            type="button"
            className="link"
            onClick={() => navigate("/sessions")}
          >
            {t("client.view_sessions")}
          </button>
        </Row>
        <Row label={t("client.gateway_traffic")}>
          <button
            type="button"
            className="link"
            onClick={() => navigate(`/requests?client=${entry.id}`)}
          >
            {t("client.view_logs")}
          </button>
        </Row>
        <p className="pt-1 text-xs text-text-secondary">
          {group?.current?.expected
            ? t("client.will_use", {
                line: lineName(protocol),
                provider: group.current.expected.provider_name,
              })
            : t("client.will_use_none", { line: lineName(protocol) })}
        </p>
      </InspectorSection>
      <div id="client-history">
        <Backups
          client={client}
          now={now}
          onRestore={(id) => setChange({ kind: "restore", history_id: id })}
        />
      </div>
      {change && (
        <ClientChangeDialog
          request={change}
          name={name}
          onClose={() => setChange(null)}
          onDone={() => {
            setChange(null);
            void readProcesses();
          }}
        />
      )}
      {isTesting && (
        <ClientTestDialog client={client} onClose={() => setTesting(false)} />
      )}
      {confirmDialog}
    </>
  );
}

function Row({
  label,
  children,
}: {
  label: string;
  children: React.ReactNode;
}) {
  return (
    <div className="flex min-h-10 items-center gap-4 border-t border-border py-2 first:border-t-0">
      <span className="w-44 flex-none text-text-secondary">{label}</span>
      <div className="min-w-0 flex-1 text-right">{children}</div>
    </div>
  );
}

function FileActions({ id }: { id: Client["entry"]["id"] }) {
  const { t } = useI18n();
  const { open, snippet } = CLIENT_FILES[id];
  const attempt = async (work: () => Promise<unknown>) => {
    try {
      await work();
    } catch (reason) {
      toast("error", (reason as api.AppError).message ?? String(reason));
    }
  };
  const copy = async (read: () => Promise<string>) => {
    await writeText(await read());
    toast("success", t("file.copied"));
  };
  return (
    <>
      {open && (
        <Button kind="ghost" onClick={() => void attempt(open)}>
          {t("file.open")}
        </Button>
      )}
      {snippet && (
        <IconButton
          icon={Copy}
          label={t("file.copy")}
          onClick={() => void attempt(() => copy(snippet))}
        />
      )}
    </>
  );
}

function StateNotice({ client }: { client: Client }) {
  const { t } = useI18n();
  const { entry, status } = client;
  if (entry.connect_support !== "supported") {
    const key =
      entry.connect_support === "unsupported_platform"
        ? "client.unsupported"
        : "client.third_party";
    return <Notice>{t(key)}</Notice>;
  }
  if (status.state === "stale_address") {
    const address = status.differences.find((d) => d.field === "base_url");
    return (
      <Notice tone="warn">
        {t("client.stale_address_body", {
          actual: address?.actual ?? "—",
          expected: address?.expected ?? "—",
        })}
      </Notice>
    );
  }
  if (status.state === "stale_token") {
    return <Notice tone="warn">{t("client.stale_token_body")}</Notice>;
  }
  if (status.state === "unreadable" && status.read_failure) {
    return (
      <Notice tone="bad">
        {t("client.unreadable_body", {
          path: status.read_failure.path,
          why: t(`client.read.${status.read_failure.reason}`),
        })}
      </Notice>
    );
  }
  return null;
}

/// 「配置写了」「进程在跑」「真的请求成功过」是三件事，分开显示。
function Facts({
  client,
  processes,
  now,
}: {
  client: Client;
  processes: RunningProcess[] | null;
  now: number;
}) {
  const { t } = useI18n();
  const { ago } = useLineText();
  const { status } = client;
  const { last_success: success } = status;
  const written = !status.is_config_written
    ? "client.written_no"
    : status.matches_current_gateway
      ? "client.written_yes"
      : "client.written_stale";
  const succeeded =
    success.state === "succeeded"
      ? t(
          success.is_after_last_change
            ? "client.success_after"
            : "client.success_before",
          {
            time: ago(success.timestamp, now),
            provider: success.provider ?? "—",
          }
        )
      : t(
          success.state === "never_observed"
            ? "client.success_never"
            : "client.success_unknown"
        );
  const running =
    processes && processes.length > 0
      ? t("client.running_n", { n: processes.length })
      : processes
        ? t("client.running_none")
        : "—";
  const rows = [
    [t("client.written"), t(written)],
    [t("client.success"), succeeded],
    [t("client.running"), running],
  ];
  return (
    <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1">
      {rows.map(([label, value]) => (
        <div key={label} className="contents">
          <dt className="text-text-muted">{label}</dt>
          <dd>{value}</dd>
        </div>
      ))}
    </dl>
  );
}

function RestartCodex() {
  const { t } = useI18n();
  const [isAvailable, setAvailable] = useState(false);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let isCurrent = true;
    api
      .codexDesktopAvailable()
      .then((value) => isCurrent && setAvailable(value))
      .catch(() => isCurrent && setAvailable(false));
    return () => {
      isCurrent = false;
    };
  }, []);
  if (!isAvailable) return null;
  const restart = async () => {
    setBusy(true);
    try {
      await api.restartCodexDesktop();
      toast("success", t("client.codex_restarted"));
    } catch (reason) {
      toast("error", (reason as api.AppError).message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Button busy={busy} onClick={() => void restart()}>
      {t("client.restart_codex")}
    </Button>
  );
}

function Backups({
  client,
  now,
  onRestore,
}: {
  client: Client;
  now: number;
  onRestore: (id: string) => void;
}) {
  const { t } = useI18n();
  const { ago } = useLineText();
  const [confirm, confirmDialog] = useConfirm();
  const [entries, setEntries] = useState<HistoryEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const { id } = client.entry;
  const read = useCallback(async () => {
    try {
      setEntries(await api.listClientApplyHistory(id));
      setError(null);
    } catch (reason) {
      setError((reason as api.AppError).message);
    }
  }, [id]);
  // 每次状态刷新（写入、撤销之后）都重新读一遍。
  useEffect(() => {
    void read();
  }, [read, client.status]);

  const remove = (entry: HistoryEntry) =>
    confirm({
      title: t("client.delete_backup_title", {
        time: ago(entry.created_at, now),
      }),
      body: t("client.delete_backup_body"),
      confirmLabel: t("client.delete"),
      danger: true,
      run: async () => {
        await api.deleteClientApplyHistory(entry.id);
        await read();
      },
    });

  return (
    <InspectorSection title={t("client.backups")}>
      {error && <p className="text-error">{error}</p>}
      {entries?.length === 0 && (
        <p className="text-text-muted">{t("client.no_backups")}</p>
      )}
      <ul className="flex flex-col gap-1.5">
        {entries?.map((entry) => (
          <li key={entry.id} className="flex items-center gap-2">
            <div className="min-w-0 flex-1">
              <div>
                {t(
                  entry.is_initial
                    ? "client.backup_initial"
                    : "client.backup_before"
                )}
              </div>
              <div
                className="truncate text-xs text-text-muted"
                title={entry.summary}
              >
                {ago(entry.created_at, now)}
              </div>
            </div>
            <Button kind="ghost" onClick={() => onRestore(entry.id)}>
              {t("client.restore")}
            </Button>
            {!entry.is_initial && (
              <IconButton
                icon={Trash2}
                label={t("client.delete_backup")}
                onClick={() => remove(entry)}
              />
            )}
          </li>
        ))}
      </ul>
      {confirmDialog}
    </InspectorSection>
  );
}
