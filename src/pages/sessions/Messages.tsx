import { memo } from "react";
import { ChevronRight } from "lucide-react";
import { MarkdownContent } from "@/components/common/MarkdownContent";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { HistoryMessage, LiveMessage } from "@/lib/bindings";

export interface Row {
  key: string;
  role: string;
  kind: string;
  text: string;
  isTextTruncated: boolean;
  toolName: string;
  toolDetail: string;
  isDetailTruncated: boolean;
  isStreaming: boolean;
}

export function rowFromHistory(message: HistoryMessage, index: number): Row {
  return {
    key: `${message.id}:${index}`,
    role: message.role,
    kind: message.kind,
    text: message.text,
    isTextTruncated: message.text_truncated,
    toolName: message.tool_name ?? "",
    toolDetail: message.tool_detail ?? "",
    isDetailTruncated: message.tool_detail_truncated,
    isStreaming: false,
  };
}

export function rowFromLive(message: LiveMessage): Row {
  return {
    key: message.key,
    role: message.role,
    kind: message.kind,
    text: message.text,
    isTextTruncated: false,
    toolName: message.tool_name,
    toolDetail: message.tool_detail,
    isDetailTruncated: false,
    isStreaming: message.streaming,
  };
}

const ROLES = new Set(["user", "assistant", "tool", "system"]);

function isSame(previous: { row: Row }, next: { row: Row }): boolean {
  return (Object.keys(next.row) as (keyof Row)[]).every(
    (field) => previous.row[field] === next.row[field]
  );
}

/// 实时内容每秒刷新一次，没变的消息不重画，展开的工具详情也不会被收回。
export const MessageRow = memo(function MessageRow({ row }: { row: Row }) {
  const { t } = useI18n();
  const isUser = row.role === "user";
  const role = t(`sess.role.${ROLES.has(row.role) ? row.role : "unknown"}`);
  const note =
    row.kind === "pending_input" || row.kind === "cancelled_input"
      ? t(`sess.input.${row.kind}`)
      : null;
  return (
    <li
      aria-label={role}
      className={cn(
        "min-w-0 [overflow-wrap:anywhere]",
        isUser && "rounded-lg bg-hover px-3 py-2",
        row.role === "system" && "text-text-muted"
      )}
    >
      {(isUser || row.role === "system" || !ROLES.has(row.role)) && (
        <p className="text-xs text-text-muted">
          {note ? `${role}${t("ui.comma")}${note}` : role}
        </p>
      )}
      {row.text &&
        (row.role === "assistant" ? (
          <MarkdownContent content={row.text} />
        ) : (
          <p className="whitespace-pre-wrap">{row.text}</p>
        ))}
      {row.isStreaming && (
        <span className="spinner mt-1 text-text-muted" role="img">
          <span className="sr-only">{t("sess.streaming")}</span>
        </span>
      )}
      {row.isTextTruncated && (
        <p className="text-xs text-text-muted">{t("sess.truncated")}</p>
      )}
      {(row.toolName || row.toolDetail) && <ToolDetails row={row} />}
    </li>
  );
}, isSame);

function ToolDetails({ row }: { row: Row }) {
  const { t } = useI18n();
  const firstLine = row.toolDetail.split("\n", 1)[0];
  return (
    <details className="group min-w-0 rounded-md border border-border">
      <summary className="flex cursor-pointer list-none items-center gap-2 px-2.5 py-1.5 text-text-secondary">
        <ChevronRight
          aria-hidden="true"
          className="h-3.5 w-3.5 flex-none transition-transform group-open:rotate-90"
        />
        <span className="flex-none">{row.toolName || t("sess.tool_call")}</span>
        <code className="min-w-0 truncate font-mono text-xs text-text-muted">
          {firstLine}
        </code>
      </summary>
      {row.toolDetail && (
        <pre className="max-h-72 overflow-auto whitespace-pre-wrap border-t border-border px-3 py-2 font-mono text-xs text-text-secondary [overflow-wrap:anywhere]">
          {row.toolDetail}
        </pre>
      )}
      {row.isDetailTruncated && (
        <p className="px-3 pb-2 text-xs text-text-muted">
          {t("sess.truncated")}
        </p>
      )}
    </details>
  );
}
