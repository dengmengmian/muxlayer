import { useCallback, useEffect, useRef, useState } from "react";
import { useSearchParams } from "react-router-dom";
import * as api from "@/lib/api";
import {
  Blank,
  Button,
  Dot,
  LoadFailed,
  Loading,
  Notice,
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

const POLL_INTERVAL = 30_000;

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
  const shown = (isFiltered ? troubled : matrix.servers).filter((row) =>
    [row.name, ...row.cells.map(summaryOf)].some((text) =>
      text.toLowerCase().includes(needle)
    )
  );
  const broken = matrix.servers.filter(hasIssue).length;
  const differing = matrix.servers.filter((row) => !row.is_consistent).length;
  const clientName = (client: ClientId) =>
    matrix.clients.find((column) => column.client === client)?.display_name ??
    client;
  const closeDialog = () => setDialog(null);

  return (
    <>
      <div className="flex min-w-0 flex-1 flex-col gap-3 overflow-y-auto px-6 pb-8">
        <div className="flex flex-wrap items-center gap-2">
          <p className="min-w-40 flex-1 text-text-secondary">
            {t("mcp.summary", { n: matrix.servers.length })}
            {differing > 0 && ` · ${t("mcp.summary_differ", { n: differing })}`}
            {broken > 0 && ` · ${t("mcp.summary_issue", { n: broken })}`}
          </p>
          {troubled.length > 0 && (
            <Button
              aria-pressed={isFiltered}
              onClick={() => setOnlyIssues(!isFiltered)}
            >
              {t("mcp.only_issues")}
            </Button>
          )}
          {matrix.servers.length > 0 && (
            <input
              type="search"
              aria-label={t("mcp.search")}
              placeholder={t("mcp.search")}
              className="form-input w-44"
              value={query}
              onChange={(event) => setQuery(event.target.value)}
            />
          )}
          <Button onClick={() => setDialog({ kind: "import" })}>
            {t("mcp.import")}
          </Button>
          <Button
            disabled={matrix.servers.length === 0}
            onClick={() => setDialog({ kind: "export" })}
          >
            {t("mcp.export")}
          </Button>
          <Button kind="primary" onClick={() => setDialog({ kind: "add" })}>
            {t("mcp.add")}
          </Button>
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
            <MatrixTable
              matrix={matrix}
              rows={shown}
              selected={selected?.name ?? null}
              onSelect={select}
            />
            {shown.length === 0 && (
              <p className="text-text-secondary">
                {t("mcp.search_none", { q: query.trim() })}
              </p>
            )}
            <p className="text-xs text-text-muted">{t("mcp.note")}</p>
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

const needsLook = (row: McpRow) => hasIssue(row) || !row.is_consistent;

const hasIssue = (row: McpRow) =>
  row.cells.some((cell) => cell.issues.length > 0);

function MatrixTable({
  matrix,
  rows,
  selected,
  onSelect,
}: {
  matrix: McpMatrix;
  rows: McpRow[];
  selected: string | null;
  onSelect: (name: string) => void;
}) {
  const { t } = useI18n();
  return (
    <table className="w-full table-fixed border-collapse text-left">
      <thead>
        <tr className="border-b border-border text-xs text-text-secondary">
          <th className="py-2 pl-2 font-normal">{t("mcp.column_server")}</th>
          {matrix.clients.map((column) => (
            <th key={column.client} className="w-[92px] px-2 py-2 font-normal">
              {column.display_name}
            </th>
          ))}
        </tr>
      </thead>
      <tbody>
        {rows.map((row) => (
          <tr
            key={row.name}
            onClick={() => onSelect(row.name)}
            className={cn(
              "cursor-pointer border-b border-border",
              row.name === selected ? "bg-selected" : "hover:bg-hover"
            )}
          >
            <th scope="row" className="py-2 pl-2 font-normal">
              <span className="flex min-w-0 items-center gap-2">
                <button
                  type="button"
                  aria-pressed={row.name === selected}
                  onClick={(event) => {
                    event.stopPropagation();
                    onSelect(row.name);
                  }}
                  className="min-w-0 truncate text-left font-semibold"
                >
                  {row.name}
                </button>
                {hasIssue(row) && <Tag tone="bad">{t("mcp.has_issue")}</Tag>}
                {!row.is_consistent && (
                  <Tag tone="warn">{t("mcp.differs")}</Tag>
                )}
              </span>
              <span className="block truncate font-mono text-xs text-text-secondary">
                {summaryOf(row.cells[0])}
              </span>
            </th>
            {matrix.clients.map((column) => (
              <td
                key={column.client}
                className="px-2 py-2 align-middle text-xs"
              >
                <CellText row={row} column={column} />
              </td>
            ))}
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function CellText({ row, column }: { row: McpRow; column: McpClientColumn }) {
  const { t } = useI18n();
  const state = columnState(row, column);
  if (state.kind === "unknown") {
    return <span className="text-error">{t("mcp.cell.unknown")}</span>;
  }
  if (state.kind === "none") {
    return <span className="text-text-muted">—</span>;
  }
  const { cell, isProjectOnly, count } = state;
  const text = row.is_consistent
    ? t(cell.is_enabled ? "mcp.cell.on" : "mcp.cell.off")
    : t("mcp.cell.variant", { v: variantLetter(cell.variant) });
  return (
    <span className="flex flex-col">
      <span className="flex items-center gap-1.5">
        <Dot tone={row.is_consistent ? "neutral" : "warn"} />
        {text}
      </span>
      {!row.is_consistent && !cell.is_enabled && (
        <span className="text-text-secondary">{t("mcp.cell.off")}</span>
      )}
      {isProjectOnly && (
        <span className="text-text-secondary">
          {t("mcp.cell.project", { n: count })}
        </span>
      )}
    </span>
  );
}
