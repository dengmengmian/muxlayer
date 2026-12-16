import { useCallback, useEffect, useRef, useState } from "react";
import { Download, FileUp, Plug, Plus, Trash2 } from "lucide-react";
import { useSearchParams } from "react-router-dom";
import * as api from "@/lib/api";
import {
  Blank,
  Button,
  Dot,
  IconButton,
  LoadFailed,
  Loading,
  Notice,
  Segmented,
  Tag,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { usePolling } from "@/lib/usePolling";
import { cn } from "@/lib/utils";
import type {
  ClientId,
  McpCell,
  McpClientColumn,
  McpMatrix,
  McpRow,
} from "@/lib/bindings";
import {
  McpChangeDialog,
  type McpChange,
} from "./extensions/mcp/McpChangeDialog";
import { columnState, summaryOf, variantLetter } from "./extensions/mcp/model";
import { PlacesDialog, type PlacesMode } from "./extensions/mcp/PlacesDialog";
import { ServerFormDialog } from "./extensions/mcp/ServerFormDialog";
import { ServerInspector } from "./extensions/mcp/ServerInspector";
import { ExportDialog, ImportDialog } from "./extensions/mcp/TransferDialogs";
import { sourceTone } from "./extensions/sourceTone";

const POLL_INTERVAL = 30_000;
const ALL = "all";
/** 原型里的顺序：Codex、Claude Code、OpenCode、Gemini CLI。 */
const CLIENT_ORDER: readonly ClientId[] = [
  "codex",
  "claude_code",
  "opencode",
  "gemini",
];

type ClientFilter = ClientId | typeof ALL;

type OpenDialog =
  | { kind: "add" | "import" | "export" }
  | { kind: "edit"; name: string; cell: McpCell }
  | { kind: "places"; mode: PlacesMode; row: McpRow };

function useMatrix() {
  const [matrix, setMatrix] = useState<McpMatrix | null>(null);
  const [error, setError] = useState<string | null>(null);
  const latest = useRef(0);
  const load = useCallback(async () => {
    const mine = ++latest.current;
    try {
      const value = await api.getMcpMatrix();
      if (mine !== latest.current) return;
      setMatrix(value);
      setError(null);
    } catch (reason) {
      if (mine === latest.current) setError((reason as api.AppError).message);
    }
  }, []);
  useEffect(() => {
    void load();
  }, [load]);
  // 这些文件也会被工具自己改，切回窗口时要看到最新的。
  usePolling(load, POLL_INTERVAL);
  return { matrix, error, load };
}

export function Mcp() {
  const { t } = useI18n();
  const { matrix, error, load } = useMatrix();
  const [params, setParams] = useSearchParams();
  const [dialog, setDialog] = useState<OpenDialog | null>(null);
  const [change, setChange] = useState<McpChange | null>(null);
  const [query, setQuery] = useState("");
  const [client, setClient] = useState<ClientFilter>(ALL);
  const [isOnlyIssues, setOnlyIssues] = useState(false);

  if (!matrix) {
    if (!error) return <Loading className="flex-1" />;
    return (
      <LoadFailed
        title={t("mcp.load_failed")}
        message={error}
        onRetry={() => void load()}
      />
    );
  }

  const selectedName = params.get("server");
  const selected = matrix.servers.find((row) => row.name === selectedName);
  const select = (name: string | null) =>
    setParams(name ? { server: name } : {}, { replace: true });
  const needle = query.trim().toLowerCase();
  const troubled = matrix.servers.filter(needsLook);
  // 问题都修好后开关会消失，列表也要跟着恢复。
  const isFiltered = isOnlyIssues && troubled.length > 0;
  const shown = (isFiltered ? troubled : matrix.servers).filter(
    (row) =>
      (client === ALL || row.cells.some((cell) => cell.client === client)) &&
      [row.name, ...row.cells.map(summaryOf)].some((text) =>
        text.toLowerCase().includes(needle)
      )
  );
  const orderedClients = [...matrix.clients].sort(
    (a, b) => clientRank(a.client) - clientRank(b.client)
  );
  const clientName = (id: ClientId) =>
    matrix.clients.find((column) => column.client === id)?.display_name ?? id;
  const closeDialog = () => setDialog(null);

  return (
    <>
      <div className="flex min-w-0 flex-1 flex-col gap-3 overflow-y-auto px-[34px] pb-8 pt-4">
        <div className="flex flex-wrap items-center gap-2">
          <Segmented
            label={t("mcp.filter")}
            value={client}
            options={[
              [ALL, t("mcp.all")] as const,
              ...orderedClients.map(
                (column) => [column.client, column.display_name] as const
              ),
            ]}
            onChange={setClient}
          />
          <div className="ml-auto flex flex-wrap items-center justify-end gap-2">
            {matrix.servers.length > 0 && (
              <div className="w-44 flex-none">
                <input
                  type="search"
                  aria-label={t("mcp.search")}
                  placeholder={t("mcp.search")}
                  className="form-input"
                  value={query}
                  onChange={(event) => setQuery(event.target.value)}
                />
              </div>
            )}
            {troubled.length > 0 && (
              <Button
                aria-pressed={isFiltered}
                onClick={() => setOnlyIssues(!isFiltered)}
              >
                {t("mcp.only_issues")}
              </Button>
            )}
            <Button onClick={() => setDialog({ kind: "import" })}>
              <FileUp className="h-4 w-4" aria-hidden="true" />
              {t("mcp.import")}
            </Button>
            <Button
              disabled={matrix.servers.length === 0}
              onClick={() => setDialog({ kind: "export" })}
            >
              <Download className="h-4 w-4" aria-hidden="true" />
              {t("mcp.export")}
            </Button>
            <Button kind="primary" onClick={() => setDialog({ kind: "add" })}>
              <Plus className="h-4 w-4" aria-hidden="true" />
              {t("mcp.add")}
            </Button>
          </div>
        </div>
        {error && <Notice tone="warn">{t("mcp.stale", { error })}</Notice>}
        {matrix.clients
          .filter((column) => column.read_error)
          .map((column) => (
            <Notice key={column.client} tone="bad">
              {t("mcp.client_unreadable", {
                name: column.display_name,
                error: column.read_error?.message ?? "",
              })}
            </Notice>
          ))}
        {matrix.servers.length === 0 ? (
          <Blank title={t("mcp.empty")}>{t("mcp.empty_body")}</Blank>
        ) : (
          <>
            <ul className="flex flex-col">
              {shown.map((row) => (
                <ServerRow
                  key={row.name}
                  row={row}
                  columns={orderedClients}
                  clientName={clientName}
                  isSelected={row.name === selectedName}
                  onOpen={() => select(row.name)}
                  onSync={() =>
                    setDialog({ kind: "places", mode: "sync", row })
                  }
                  onDelete={() =>
                    setDialog({ kind: "places", mode: "delete", row })
                  }
                />
              ))}
            </ul>
            {shown.length === 0 && (
              <p className="text-text-secondary">
                {query.trim()
                  ? t("mcp.search_none", { q: query.trim() })
                  : t("mcp.empty_client", {
                      name: client === ALL ? "" : clientName(client),
                    })}
              </p>
            )}
            <Notice>{t("mcp.note")}</Notice>
          </>
        )}
      </div>
      {selected && (
        <ServerInspector
          key={selected.name}
          matrix={matrix}
          row={selected}
          onEdit={(cell) =>
            setDialog({ kind: "edit", name: selected.name, cell })
          }
          onPick={(mode) => setDialog({ kind: "places", mode, row: selected })}
          onClose={() => select(null)}
        />
      )}
      {(dialog?.kind === "add" || dialog?.kind === "edit") && (
        <ServerFormDialog
          matrix={matrix}
          editing={dialog.kind === "edit" ? dialog : null}
          onSubmit={setChange}
          onClose={closeDialog}
        />
      )}
      {dialog?.kind === "places" && (
        <PlacesDialog
          mode={dialog.mode}
          matrix={matrix}
          row={dialog.row}
          onSubmit={setChange}
          onClose={closeDialog}
        />
      )}
      {dialog?.kind === "import" && (
        <ImportDialog
          matrix={matrix}
          onSubmit={setChange}
          onClose={closeDialog}
        />
      )}
      {dialog?.kind === "export" && <ExportDialog onClose={closeDialog} />}
      {change && (
        <McpChangeDialog
          change={change}
          clientName={clientName}
          onChanged={load}
          onClose={(isDone) => {
            setChange(null);
            if (isDone) closeDialog();
          }}
        />
      )}
    </>
  );
}

const clientRank = (client: ClientId) => {
  const index = CLIENT_ORDER.indexOf(client);
  return index < 0 ? CLIENT_ORDER.length : index;
};

const needsLook = (row: McpRow) => hasIssue(row) || !row.is_consistent;

const hasIssue = (row: McpRow) =>
  row.cells.some((cell) => cell.issues.length > 0);

function ServerRow({
  row,
  columns,
  clientName,
  isSelected,
  onOpen,
  onSync,
  onDelete,
}: {
  row: McpRow;
  columns: McpClientColumn[];
  clientName: (client: ClientId) => string;
  isSelected: boolean;
  onOpen: () => void;
  onSync: () => void;
  onDelete: () => void;
}) {
  const { t } = useI18n();
  const primary = row.cells[0];
  const summary = primary ? summaryOf(primary) : "";
  const envKeys = [
    ...new Set(row.cells.flatMap((cell) => cell.env.map((item) => item.key))),
  ];
  return (
    <li
      className={cn(
        "flex items-start gap-3 border-b border-border py-3",
        isSelected && "bg-selected"
      )}
    >
      <span
        aria-hidden="true"
        className={cn(
          "tile mt-0.5",
          `tone-${sourceTone(primary?.client ?? "")}`
        )}
      >
        <Plug className="h-[18px] w-[18px]" />
      </span>
      <button
        type="button"
        aria-label={row.name}
        aria-pressed={isSelected}
        onClick={onOpen}
        className="min-w-0 flex-1 rounded-sm text-left"
      >
        <span className="flex min-w-0 flex-wrap items-center gap-2">
          <span className="truncate font-semibold">{row.name}</span>
          {hasIssue(row) && <Tag tone="bad">{t("mcp.has_issue")}</Tag>}
          {!row.is_consistent && <Tag tone="warn">{t("mcp.differs")}</Tag>}
        </span>
        {summary && (
          <span className="mt-0.5 block truncate text-[13px] text-text-secondary">
            {primary && <span>{clientName(primary.client)}</span>}
            <span className="px-2 text-text-muted">·</span>
            <span className="font-mono text-xs">{summary}</span>
          </span>
        )}
        {envKeys.length > 0 && (
          <span className="mt-0.5 block truncate text-xs text-text-secondary">
            {t("mcp.env_hint", { keys: envKeys.join("、") })}
          </span>
        )}
        <span className="mt-1 flex flex-wrap items-center gap-x-3 gap-y-1 text-xs">
          {columns.map((column) => (
            <ClientState key={column.client} row={row} column={column} />
          ))}
        </span>
      </button>
      <span className="flex flex-none flex-wrap items-center justify-end gap-2 self-center">
        <Button onClick={onOpen}>{t("mcp.edit")}</Button>
        <Button onClick={onSync}>{t("mcp.sync_short")}</Button>
        <IconButton
          label={t("mcp.delete_label", { name: row.name })}
          icon={Trash2}
          onClick={onDelete}
        />
      </span>
    </li>
  );
}

function ClientState({
  row,
  column,
}: {
  row: McpRow;
  column: McpClientColumn;
}) {
  const { t } = useI18n();
  const state = columnState(row, column);
  if (state.kind === "unknown") {
    return (
      <span className="inline-flex items-center gap-1.5 text-error">
        <Dot tone="bad" />
        <span>{column.display_name}</span>
        <span>{t("mcp.cell.unknown")}</span>
      </span>
    );
  }
  if (state.kind === "none") {
    return (
      <span className="inline-flex items-center gap-1.5 text-text-muted">
        <Dot tone="neutral" />
        <span>{column.display_name}</span>
        <span>{t("mcp.cell.none")}</span>
      </span>
    );
  }
  const { cell, isProjectOnly, count } = state;
  const base = row.is_consistent
    ? t(cell.is_enabled ? "mcp.cell.on" : "mcp.cell.off")
    : t("mcp.cell.variant", { v: variantLetter(cell.variant) });
  const text = isProjectOnly
    ? `${base} · ${t("mcp.cell.project", { n: count })}`
    : base;
  return (
    <span className="inline-flex items-center gap-1.5">
      <Dot tone={row.is_consistent ? "neutral" : "warn"} />
      <span className="text-text-secondary">{column.display_name}</span>
      <span className="text-text-muted">{text}</span>
    </span>
  );
}
