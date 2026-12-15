import { useEffect, useState } from "react";
import { Ellipsis } from "lucide-react";
import * as api from "@/lib/api";
import {
  IconButton,
  LoadFailed,
  Loading,
  Menu,
  MenuDivider,
  MenuItem,
  useConfirm,
  Cost,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cn, formatTimestamp } from "@/lib/utils";
import { useClients } from "@/store/clients";
import { useLines } from "@/store/lines";
import type { SessionUsageSummary } from "@/lib/bindings";
import { ConversationDialog } from "./ConversationDialog";
import { clientNameOf, shortId, tokenText, type Filters } from "./model";

const SESSION_LIMIT = 100;
const WIDE = "hidden @min-[820px]/main:table-cell";
const KNOWN_SOURCES = [
  "gateway",
  "claude_session",
  "codex_session",
  "gemini_session",
  "mixed",
];

interface SessionUsageProps {
  filters: Filters;
  onShowRequests: (patch: Partial<Filters>) => void;
}

export function SessionUsage({ filters, onShowRequests }: SessionUsageProps) {
  const { t, locale } = useI18n();
  const signal = useLines((s) => s.value);
  const clients = useClients((s) => s.value);
  const [rows, setRows] = useState<SessionUsageSummary[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [version, setVersion] = useState(0);
  const [reading, setReading] = useState<SessionUsageSummary | null>(null);
  const [ask, dialog] = useConfirm();
  const { q, provider, source } = filters;
  const client = clientNameOf(filters.client, clients);

  useEffect(() => {
    let isCurrent = true;
    api
      .aggregateRequestLogsBySession(
        {
          keyword: q || undefined,
          provider: provider || undefined,
          client: client || undefined,
          source: (source === "imported" ? "session_log" : source) || undefined,
        },
        SESSION_LIMIT
      )
      .then((value) => {
        if (!isCurrent) return;
        setRows(value);
        setError(null);
      })
      .catch((reason: api.AppError) => {
        if (isCurrent) setError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, [q, provider, client, source, signal, version]);

  const reload = () => setVersion((value) => value + 1);
  const remove = (row: SessionUsageSummary) =>
    ask({
      title: t("req.session_delete_title"),
      body: t("req.session_delete_body", {
        id: shortId(row.session_id),
        n: row.request_count,
      }),
      confirmLabel: t("req.session_delete"),
      danger: true,
      run: async () => {
        await api.deleteSession(row.session_id);
        reload();
      },
    });

  if (error) return <LoadFailed message={error} onRetry={reload} />;
  if (!rows) return <Loading className="px-0" />;
  if (rows.length === 0) {
    return <p className="text-text-secondary">{t("req.sessions_none")}</p>;
  }
  return (
    <div>
      <table className="w-full table-fixed text-left tabular-nums">
        <thead className="text-xs text-text-muted">
          <tr>
            <th className="py-1.5 font-normal">{t("req.by.session")}</th>
            <th className={cn("py-1.5 font-normal", WIDE)}>
              {t("req.col.provider")}
            </th>
            <th className="w-28 py-1.5 font-normal">{t("req.col.last")}</th>
            <th className="w-16 py-1.5 text-right font-normal">
              {t("req.col.calls")}
            </th>
            <th className="w-20 py-1.5 text-right font-normal">
              {t("req.col.tokens")}
            </th>
            <th className="w-20 py-1.5 text-right font-normal">
              {t("req.col.cost")}
            </th>
            <th className="w-10" />
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr
              key={row.session_id}
              className="border-t border-border align-top"
            >
              <td className="py-1.5 pr-3">
                <button
                  type="button"
                  title={row.session_id}
                  className="link font-mono text-xs"
                  onClick={() => setReading(row)}
                >
                  {shortId(row.session_id)}
                </button>
                <div className="truncate text-xs text-text-muted">
                  {[
                    KNOWN_SOURCES.includes(row.source)
                      ? t(`req.source.${row.source}`)
                      : row.source,
                    row.model,
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                </div>
              </td>
              <td className={cn("truncate py-1.5 pr-3", WIDE)}>
                {row.providers.join(t("prov.list_join")) || "—"}
              </td>
              <td className="py-1.5">
                {formatTimestamp(row.last_seen, locale)}
              </td>
              <td className="py-1.5 text-right">{row.request_count}</td>
              <td className="py-1.5 text-right">
                {tokenText(row.input_tokens + row.output_tokens)}
              </td>
              <td className="py-1.5 text-right">
                <Cost
                  cost={row.cost}
                  calls={row.request_count}
                  unpriced={row.unpriced_count}
                />
              </td>
              <td className="py-0.5 text-right">
                <SessionMenu
                  row={row}
                  onRead={() => setReading(row)}
                  onShow={() => onShowRequests({ session: row.session_id })}
                  onDelete={() => remove(row)}
                />
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      <p className="pt-2 text-xs text-text-muted">
        {t("req.sessions_note", { n: rows.length })}
      </p>
      {reading && (
        <ConversationDialog
          sessionId={reading.session_id}
          source={reading.source}
          onClose={() => setReading(null)}
        />
      )}
      {dialog}
    </div>
  );
}

function SessionMenu({
  row,
  onRead,
  onShow,
  onDelete,
}: {
  row: SessionUsageSummary;
  onRead: () => void;
  onShow: () => void;
  onDelete: () => void;
}) {
  const { t } = useI18n();
  const label = t("req.session_actions", { id: shortId(row.session_id) });
  return (
    <Menu
      label={label}
      trigger={(props) => (
        <IconButton label={label} icon={Ellipsis} {...props} />
      )}
    >
      {(close) => {
        const run = (action: () => void) => () => {
          close();
          action();
        };
        return (
          <>
            <MenuItem onClick={run(onRead)}>{t("req.session_read")}</MenuItem>
            <MenuItem onClick={run(onShow)}>
              {t("req.session_requests")}
            </MenuItem>
            <MenuDivider />
            <MenuItem danger onClick={run(onDelete)}>
              {t("req.session_delete_open")}
            </MenuItem>
          </>
        );
      }}
    </Menu>
  );
}
