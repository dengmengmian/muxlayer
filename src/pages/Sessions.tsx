import { useEffect, useRef, useState } from "react";
import { Loader2, MessagesSquare, RefreshCcw } from "lucide-react";
import { EmptyState } from "@/components/common/EmptyState";
import { useI18n } from "@/lib/i18n";
import { useDebouncedValue } from "@/lib/useDebouncedValue";
import * as api from "@/lib/api";
import type {
  HistoryMessage,
  ScanReport,
  SessionListItem,
  SessionReadPage,
  SourceError,
} from "@/lib/api";

const AGENTS = [
  { id: "", labelKey: "sessions.all_agents" },
  { id: "codeleveler", labelKey: "sessions.agent.codeleveler" },
  { id: "claude-code", labelKey: "sessions.agent.claude" },
  { id: "codex", labelKey: "sessions.agent.codex" },
] as const;

const PAGE = 50;

function sessionKey(item: Pick<SessionListItem, "agent" | "native_session_id" | "namespace">) {
  return `${item.agent}\u0000${item.native_session_id}\u0000${item.namespace}`;
}

function agentLabel(agent: string, t: (key: string) => string) {
  const match = AGENTS.find((item) => item.id === agent);
  return match ? t(match.labelKey) : agent;
}

function roleLabel(role: string, t: (key: string) => string) {
  const key = `sessions.role.${role}`;
  const label = t(key);
  return label === key ? t("sessions.role.unknown") : label;
}

function isBlocking(error: SourceError) {
  return error.availability !== "absent";
}

export function Sessions() {
  const { t } = useI18n();
  const [agent, setAgent] = useState("");
  const [project, setProject] = useState("");
  const [search, setSearch] = useState("");
  const debouncedSearch = useDebouncedValue(search, 300);
  const [projects, setProjects] = useState<string[]>([]);
  const [items, setItems] = useState<SessionListItem[]>([]);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [scan, setScan] = useState<ScanReport | null>(null);
  const [errors, setErrors] = useState<SourceError[]>([]);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [listError, setListError] = useState<string | null>(null);
  const [selected, setSelected] = useState<SessionListItem | null>(null);
  const [history, setHistory] = useState<SessionReadPage | null>(null);
  const [messages, setMessages] = useState<HistoryMessage[]>([]);
  const [reading, setReading] = useState(false);
  const [reload, setReload] = useState(0);
  const scannedReload = useRef(-1);
  const listGeneration = useRef(0);

  const applyPage = (page: api.SessionListPage, append: boolean) => {
    setItems((current) => (append ? [...current, ...page.items] : page.items));
    setNextCursor(page.next_cursor);
    setScan(page.scan);
    setErrors(page.source_errors);
  };

  useEffect(() => {
    let cancelled = false;
    const generation = ++listGeneration.current;
    const scanThisPass = scannedReload.current !== reload;
    if (scanThisPass) setRefreshing(true);
    setListError(null);
    (async () => {
      try {
        if (scanThisPass) {
          await api.sessionRefresh();
          if (cancelled) return;
          setProjects(await api.sessionProjects());
          scannedReload.current = reload;
        }
        const page = await api.sessionList({
          agent: agent || null,
          project: project || null,
          search: debouncedSearch || null,
          limit: PAGE,
        });
        if (cancelled || generation !== listGeneration.current) return;
        applyPage(page, false);
      } catch (error) {
        if (!cancelled) setListError((error as api.AppError).message || t("sessions.error_title"));
      } finally {
        if (!cancelled) {
          setLoading(false);
          setRefreshing(false);
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [agent, debouncedSearch, project, reload, t]);

  const loadMore = async () => {
    if (!nextCursor) return;
    const generation = listGeneration.current;
    const page = await api.sessionList({
      agent: agent || null,
      project: project || null,
      search: debouncedSearch || null,
      cursor: nextCursor,
      limit: PAGE,
    });
    if (generation !== listGeneration.current) return;
    applyPage(page, true);
  };

  useEffect(() => {
    if (!selected) {
      setHistory(null);
      setMessages([]);
      return;
    }
    let cancelled = false;
    setReading(true);
    api
      .sessionRead({
        agent: selected.agent,
        native_session_id: selected.native_session_id,
        namespace: selected.namespace,
        limit: 30,
      })
      .then((page) => {
        if (cancelled) return;
        setHistory(page);
        setMessages(page.messages);
      })
      .catch((error: api.AppError) => {
        if (cancelled) return;
        setHistory(null);
        setMessages([]);
        setListError(error.message || t("sessions.read_error"));
      })
      .finally(() => {
        if (!cancelled) setReading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [selected, t]);

  const loadEarlier = async () => {
    if (!selected || !history?.older_cursor) return;
    const page = await api.sessionRead({
      agent: selected.agent,
      native_session_id: selected.native_session_id,
      namespace: selected.namespace,
      cursor: history.older_cursor,
      limit: 30,
    });
    setHistory(page);
    setMessages((current) => [...page.messages, ...current]);
  };

  const blocking = errors.filter(isBlocking);
  const absent = (scan?.agents ?? []).filter((note) => note.availability === "absent");
  const showErrorEmpty = !loading && items.length === 0 && blocking.length > 0;

  return (
    <div className="flex h-full min-h-0 flex-col gap-3">
      <div className="flex flex-wrap items-center gap-2">
        {AGENTS.map((item) => (
          <button
            key={item.id || "all"}
            type="button"
            onClick={() => setAgent(item.id)}
            className={`rounded-md border px-2.5 py-1.5 text-xs ${
              agent === item.id
                ? "border-accent/40 bg-accent-soft text-accent"
                : "border-border bg-card-secondary text-text-secondary hover:text-text-primary"
            }`}
          >
            {t(item.labelKey)}
          </button>
        ))}
        <select
          aria-label={t("sessions.project")}
          value={project}
          onChange={(event) => setProject(event.target.value)}
          className="rounded-md border border-border bg-card-secondary px-2 py-1.5 text-xs text-text-primary outline-none focus:border-accent"
        >
          <option value="">{t("sessions.all_projects")}</option>
          {projects.map((item) => (
            <option key={item} value={item}>
              {item}
            </option>
          ))}
        </select>
        <input
          value={search}
          onChange={(event) => setSearch(event.target.value)}
          placeholder={t("sessions.search")}
          className="min-w-48 flex-1 rounded-md border border-border bg-card-secondary px-2 py-1.5 text-xs text-text-primary outline-none focus:border-accent"
        />
        <button
          type="button"
          onClick={() => setReload((value) => value + 1)}
          disabled={refreshing}
          className="flex items-center gap-1.5 rounded-md border border-border bg-card-secondary px-2.5 py-1.5 text-xs text-text-secondary hover:text-text-primary disabled:opacity-60"
        >
          {refreshing ? (
            <Loader2 className="h-3.5 w-3.5 animate-spin" />
          ) : (
            <RefreshCcw className="h-3.5 w-3.5" />
          )}
          {t("sessions.refresh")}
        </button>
      </div>

      {absent.map((note) => (
        <p key={note.agent} className="text-xs text-text-muted">
          {t("sessions.absent_note").replace("{agent}", agentLabel(note.agent, t))}
        </p>
      ))}

      {blocking.length > 0 && (
        <div className="rounded-md border border-error/30 bg-error-soft px-3 py-2 text-xs text-error">
          <p className="font-medium">{t("sessions.error_title")}</p>
          <ul className="mt-1 space-y-1">
            {blocking.slice(0, 5).map((error) => (
              <li key={`${error.agent}:${error.path}`}>
                {agentLabel(error.agent, t)} · {error.availability}
                {error.message ? ` · ${error.message}` : ""}
              </li>
            ))}
          </ul>
        </div>
      )}

      {listError && <p className="text-xs text-error">{listError}</p>}

      {loading ? (
        <p className="text-xs text-text-muted">{t("sessions.loading")}</p>
      ) : showErrorEmpty ? (
        <EmptyState
          icon={MessagesSquare}
          title={t("sessions.error_title")}
          description={t("sessions.error_desc")}
        />
      ) : items.length === 0 ? (
        <EmptyState
          icon={MessagesSquare}
          title={t("sessions.empty_title")}
          description={t("sessions.empty_desc")}
        />
      ) : (
        <div className="grid min-h-0 flex-1 grid-cols-1 gap-3 lg:grid-cols-[minmax(0,1fr)_minmax(18rem,24rem)]">
          <div className="min-h-0 overflow-y-auto rounded-lg border border-border">
            <ul className="divide-y divide-border">
              {items.map((item) => {
                const active = selected ? sessionKey(selected) === sessionKey(item) : false;
                const live = item.runtime_verified && item.runtime_status === "running";
                return (
                  <li key={sessionKey(item)}>
                    <button
                      type="button"
                      onClick={() => setSelected(item)}
                      className={`flex w-full flex-col gap-1 px-3 py-2.5 text-left ${
                        active ? "bg-accent-soft" : "hover:bg-hover"
                      }`}
                    >
                      <span className="flex items-center gap-2">
                        <span className="truncate text-sm font-medium text-text-primary">
                          {item.title}
                        </span>
                        <span className="shrink-0 text-[11px] text-text-muted">
                          {agentLabel(item.agent, t)}
                        </span>
                      </span>
                      <span className="truncate text-xs text-text-secondary">{item.project}</span>
                      <span className="flex flex-wrap gap-x-3 gap-y-1 text-[11px] text-text-muted">
                        <span>{item.updated_at || "—"}</span>
                        <span>{item.read_status}</span>
                        <span>
                          {t("sessions.recorded_status")}: {item.native_history_status}
                        </span>
                        {live ? (
                          <span data-testid="live-running">{t("sessions.runtime_running")}</span>
                        ) : null}
                        {item.conflict ? <span>{t("sessions.source_conflict")}</span> : null}
                      </span>
                      {item.last_message_summary ? (
                        <span className="truncate text-xs text-text-secondary">
                          {item.last_message_summary}
                        </span>
                      ) : null}
                    </button>
                  </li>
                );
              })}
            </ul>
            {nextCursor ? (
              <button
                type="button"
                onClick={() => void loadMore().catch((error: api.AppError) => setListError(error.message))}
                className="w-full border-t border-border px-3 py-2 text-xs text-text-secondary hover:text-text-primary"
              >
                {t("sessions.load_more")}
              </button>
            ) : null}
          </div>

          <aside className="min-h-0 overflow-y-auto rounded-lg border border-border p-3">
            {!selected ? (
              <p className="text-xs text-text-muted">{t("sessions.select")}</p>
            ) : (
              <SessionDetail
                item={selected}
                history={history}
                messages={messages}
                reading={reading}
                onEarlier={() =>
                  void loadEarlier().catch((error: api.AppError) =>
                    setListError(error.message || t("sessions.read_error"))
                  )
                }
              />
            )}
          </aside>
        </div>
      )}
    </div>
  );
}

function SessionDetail({
  item,
  history,
  messages,
  reading,
  onEarlier,
}: {
  item: SessionListItem;
  history: SessionReadPage | null;
  messages: HistoryMessage[];
  reading: boolean;
  onEarlier: () => void;
}) {
  const { t } = useI18n();
  const live = Boolean(history?.runtime_verified && history.runtime_status === "running");
  return (
    <div className="flex flex-col gap-3">
      <div>
        <h2 className="text-sm font-medium text-text-primary">{item.title}</h2>
        <p className="mt-1 break-all font-mono text-[11px] text-text-muted">
          {t("sessions.native_id")}: {item.native_session_id}
        </p>
        <p className="mt-1 text-[11px] text-text-muted">
          {t("sessions.project")}: {item.project}
        </p>
        <p className="mt-1 text-[11px] text-text-muted">
          {t("sessions.recorded_status")}: {history?.native_history_status ?? item.native_history_status}
        </p>
        <p className="mt-1 text-[11px] text-text-muted">{t("sessions.recorded_note")}</p>
        {live ? (
          <p data-testid="live-running" className="mt-1 text-[11px] text-info">
            {t("sessions.runtime_running")}
          </p>
        ) : (
          <p className="mt-1 text-[11px] text-text-muted">{t("sessions.runtime_unknown")}</p>
        )}
      </div>
      {history?.error ? (
        <p className="rounded-md border border-error/30 bg-error-soft px-2 py-1.5 text-xs text-error">
          {t("sessions.read_error")}: {history.error}
        </p>
      ) : null}
      {history?.read_status === "partial" ? (
        <p className="text-[11px] text-text-muted">{t("sessions.partial")}</p>
      ) : null}
      {history?.older_cursor ? (
        <button
          type="button"
          onClick={onEarlier}
          className="self-start rounded-md border border-border px-2 py-1 text-xs text-text-secondary hover:text-text-primary"
        >
          {t("sessions.load_earlier")}
        </button>
      ) : null}
      {reading ? (
        <p className="text-xs text-text-muted">{t("sessions.loading")}</p>
      ) : messages.length === 0 ? (
        <p className="text-xs text-text-muted">{t("sessions.no_messages")}</p>
      ) : (
        <ol className="space-y-2">
          {messages.map((message, index) => (
            <li key={`${message.id}:${index}`} className="rounded-md bg-card-secondary px-2.5 py-2">
              <p className="text-[11px] text-text-muted">{roleLabel(message.role, t)}</p>
              {message.text ? (
                <p className="mt-1 whitespace-pre-wrap break-words text-xs text-text-primary">
                  {message.text}
                  {message.text_truncated ? (
                    <span className="text-text-muted"> ({t("sessions.truncated")})</span>
                  ) : null}
                </p>
              ) : null}
              {message.tool_name || message.tool_detail ? (
                <details className="mt-1">
                  <summary className="cursor-pointer text-[11px] text-text-secondary">
                    {t("sessions.tool")}
                    {message.tool_name ? `: ${message.tool_name}` : ""}
                  </summary>
                  {message.tool_detail ? (
                    <pre className="mt-1 whitespace-pre-wrap break-words text-[11px] text-text-muted">
                      {message.tool_detail}
                    </pre>
                  ) : null}
                </details>
              ) : null}
            </li>
          ))}
        </ol>
      )}
    </div>
  );
}
