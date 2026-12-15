import { useEffect, useRef, useState } from "react";
import { Loader2, MessagesSquare, RefreshCcw } from "lucide-react";
import { EmptyState } from "@/components/common/EmptyState";
import { useI18n } from "@/lib/i18n";
import { useDebouncedValue } from "@/lib/useDebouncedValue";
import * as api from "@/lib/api";
import type {
  HistoryMessage,
  LiveSessionView,
  ScanReport,
  SessionListItem,
  SessionReadPage,
  SessionRef,
  SourceError,
} from "@/lib/api";

const AGENTS = [
  { id: "", labelKey: "sessions.all_agents" },
  { id: "codeleveler", labelKey: "sessions.agent.codeleveler" },
  { id: "claude-code", labelKey: "sessions.agent.claude" },
  { id: "codex", labelKey: "sessions.agent.codex" },
] as const;

const PAGE = 50;

function sessionKey(
  item: Pick<SessionListItem, "agent" | "native_session_id" | "namespace">
) {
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

function statusLabel(
  prefix: string,
  value: string,
  t: (key: string) => string
) {
  const key = `${prefix}.${value}`;
  const label = t(key);
  return label === key ? value : label;
}

function isBlocking(error: SourceError) {
  return error.availability !== "absent";
}

function sessionRef(
  item: Pick<
    SessionListItem,
    "agent" | "native_session_id" | "namespace" | "project"
  >
): SessionRef {
  return {
    agent: item.agent,
    native_session_id: item.native_session_id,
    namespace: item.namespace,
    project: item.project,
  };
}

function connectionLabel(connection: string, t: (key: string) => string) {
  const key =
    {
      synced: "sessions.leveler_synced",
      reconnecting: "sessions.runtime_reconnecting",
      stale: "sessions.runtime_stale",
      offline: "sessions.runtime_offline",
      online: "sessions.runtime_online",
      idle: "sessions.runtime_idle",
      running: "sessions.runtime_running",
      unknown: "sessions.runtime_unknown",
    }[connection] ?? "sessions.runtime_unknown";
  return t(key);
}

function clip(text: string, max: number) {
  return text.length > max ? text.slice(0, max) : text;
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
  const [loadingMore, setLoadingMore] = useState(false);
  const [loadingEarlier, setLoadingEarlier] = useState(false);
  const [listError, setListError] = useState<string | null>(null);
  const [selected, setSelected] = useState<SessionListItem | null>(null);
  const [history, setHistory] = useState<SessionReadPage | null>(null);
  const [latest, setLatest] = useState<HistoryMessage[]>([]);
  const [earlier, setEarlier] = useState<HistoryMessage[]>([]);
  const [reading, setReading] = useState(false);
  const [live, setLive] = useState<LiveSessionView | null>(null);
  const [controlError, setControlError] = useState<string | null>(null);
  const [showCreate, setShowCreate] = useState(false);
  const [draftWorkspace, setDraftWorkspace] = useState("");
  const [draftInstruction, setDraftInstruction] = useState("");
  const [collaboration, setCollaboration] = useState("chat");
  const [showSocket, setShowSocket] = useState(false);
  const [customSocket, setCustomSocket] = useState("");
  const [customWorkspace, setCustomWorkspace] = useState("");
  const [reload, setReload] = useState(0);
  const messageId = useRef("");
  const createRequest = useRef("");
  const scannedReload = useRef(-1);
  const listGeneration = useRef(0);
  const loadMoreInFlight = useRef(false);
  const loadingEarlierRef = useRef(false);
  const selectedRef = useRef<SessionListItem | null>(null);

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
          try {
            await api.sessionLevelerProbe();
          } catch {
            // 探测失败不挡住历史列表。
          }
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
        if (!cancelled)
          setListError(
            (error as api.AppError).message || t("sessions.error_title")
          );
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

  useEffect(() => {
    selectedRef.current = selected;
    messageId.current = "";
  }, [selected]);

  const loadMore = async () => {
    if (!nextCursor || loadMoreInFlight.current) return;
    loadMoreInFlight.current = true;
    setLoadingMore(true);
    const generation = listGeneration.current;
    try {
      const page = await api.sessionList({
        agent: agent || null,
        project: project || null,
        search: debouncedSearch || null,
        cursor: nextCursor,
        limit: PAGE,
      });
      if (generation !== listGeneration.current) return;
      applyPage(page, true);
    } catch (error) {
      if (generation === listGeneration.current) {
        setListError(
          (error as api.AppError).message || t("sessions.read_error")
        );
      }
    } finally {
      loadMoreInFlight.current = false;
      setLoadingMore(false);
    }
  };

  useEffect(() => {
    if (!selected) {
      setHistory(null);
      setLatest([]);
      setEarlier([]);
      return;
    }
    let cancelled = false;
    setReading(true);
    setHistory(null);
    setLatest([]);
    setEarlier([]);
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
        setLatest(page.messages);
      })
      .catch((error: api.AppError) => {
        if (cancelled) return;
        setHistory(null);
        setLatest([]);
        // 刚创建的会话还没进历史索引时，实时视图已经在。不要把这声 not found 铺到列表上。
        if (error.code === "NOT_FOUND") return;
        setListError(error.message || t("sessions.read_error"));
      })
      .finally(() => {
        if (!cancelled) setReading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [selected, t]);

  useEffect(() => {
    if (!selected || selected.agent !== "codeleveler") {
      setLive(null);
      setControlError(null);
      return;
    }
    let cancelled = false;
    const ref = sessionRef(selected);
    // 切换会话先清掉上一个会话的实时视图，避免旧消息/审批挂在新会话下。
    setLive(null);
    setControlError(null);
    api
      .sessionLevelerAttach(ref)
      .then((view) => {
        if (!cancelled) setLive(view);
      })
      .catch((error: api.AppError) => {
        if (cancelled) return;
        setLive(null);
        setControlError(error.message || t("sessions.runtime_offline"));
      });
    let polling = false;
    const timer = window.setInterval(() => {
      if (document.hidden || polling) return;
      polling = true;
      api
        .sessionLevelerView(ref)
        .then((view) => {
          if (cancelled || !view) return;
          setLive(view);
          setItems((current) =>
            current.map((item) =>
              sessionKey(item) === sessionKey(selected)
                ? {
                    ...item,
                    runtime_verified: true,
                    runtime_status: view.turn_running
                      ? "running"
                      : view.connection === "reconnecting" ||
                          view.connection === "stale" ||
                          view.connection === "offline"
                        ? view.connection
                        : view.runtime_online
                          ? "idle"
                          : "unknown",
                    native_history_status:
                      view.native_status || item.native_history_status,
                    capabilities: {
                      ...item.capabilities,
                      muxlayer_resume:
                        view.runtime_online && !view.turn_running,
                      muxlayer_attach: view.runtime_online,
                      muxlayer_submit:
                        view.runtime_online && !view.turn_running,
                      muxlayer_steer: view.runtime_online && view.turn_running,
                      muxlayer_interrupt:
                        view.runtime_online && view.turn_running,
                      muxlayer_approval: Boolean(view.approval),
                      muxlayer_clarification: Boolean(view.clarification),
                    },
                  }
                : item
            )
          );
        })
        .catch(() => undefined)
        .finally(() => {
          polling = false;
        });
    }, 1000);
    return () => {
      cancelled = true;
      window.clearInterval(timer);
    };
  }, [selected, t]);

  const loadEarlier = async () => {
    if (!selected || !history?.older_cursor || loadingEarlierRef.current)
      return;
    loadingEarlierRef.current = true;
    setLoadingEarlier(true);
    const snapshot = selected;
    try {
      const page = await api.sessionRead({
        agent: snapshot.agent,
        native_session_id: snapshot.native_session_id,
        namespace: snapshot.namespace,
        cursor: history.older_cursor,
        limit: 30,
      });
      if (selectedRef.current !== snapshot) return;
      setHistory(page);
      setEarlier((current) => [...page.messages, ...current]);
    } catch (error) {
      if (selectedRef.current === snapshot) {
        setListError(
          (error as api.AppError).message || t("sessions.read_error")
        );
      }
    } finally {
      loadingEarlierRef.current = false;
      setLoadingEarlier(false);
    }
  };

  const rememberLive = (view: LiveSessionView) => {
    setLive(view);
    setControlError(null);
  };

  const reportControl = (error: unknown) => {
    const appError = error as api.AppError;
    if (appError.code !== "LEVELER_OUTCOME_UNKNOWN") messageId.current = "";
    setControlError(appError.message || t("sessions.read_error"));
  };

  const sendLive = async (content: string): Promise<boolean> => {
    if (!selected) return false;
    if (!messageId.current) messageId.current = crypto.randomUUID();
    try {
      const outcome = await api.sessionLevelerSend(
        sessionRef(selected),
        content,
        messageId.current
      );
      messageId.current = "";
      rememberLive(outcome.view);
      return true;
    } catch (error) {
      reportControl(error);
      return false;
    }
  };

  const interruptLive = async () => {
    if (!selected) return;
    try {
      rememberLive(
        (await api.sessionLevelerInterrupt(sessionRef(selected))).view
      );
    } catch (error) {
      reportControl(error);
    }
  };

  const openRuntime = async () => {
    if (!selected) return;
    try {
      rememberLive(await api.sessionLevelerOpen(sessionRef(selected)));
    } catch (error) {
      reportControl(error);
    }
  };

  const continueTask = async () => {
    if (!selected) return;
    try {
      rememberLive(
        (await api.sessionLevelerResume(sessionRef(selected), "")).view
      );
    } catch (error) {
      reportControl(error);
    }
  };

  const resolveApproval = async (requestId: string, decision: string) => {
    if (!selected) return;
    try {
      rememberLive(
        (
          await api.sessionLevelerApproval(
            sessionRef(selected),
            requestId,
            decision
          )
        ).view
      );
    } catch (error) {
      reportControl(error);
    }
  };

  const answerClarification = async (requestId: string, answers: string[]) => {
    if (!selected) return;
    try {
      rememberLive(
        (
          await api.sessionLevelerClarification(
            sessionRef(selected),
            requestId,
            answers
          )
        ).view
      );
    } catch (error) {
      reportControl(error);
    }
  };

  const createSession = async () => {
    const workspace = draftWorkspace.trim();
    if (!workspace) return;
    if (!createRequest.current) createRequest.current = crypto.randomUUID();
    try {
      const view = await api.sessionLevelerCreate(
        workspace,
        draftInstruction,
        collaboration,
        createRequest.current
      );
      createRequest.current = "";
      rememberLive(view);
      setSelected({
        device_id: "",
        agent: "codeleveler",
        native_session_id: view.native_session_id,
        namespace: view.namespace,
        title: draftInstruction.trim() || view.native_session_id,
        title_source: "goal",
        project: view.project,
        cwd: view.project,
        created_at: null,
        updated_at: null,
        last_message_summary: null,
        read_status: "readable",
        source_availability: "available",
        last_error: null,
        native_history_status: view.native_status || "unknown",
        native_status_source: "runtime",
        runtime_status: view.turn_running ? "running" : "idle",
        runtime_verified: true,
        conflict: false,
        source_path: "",
        message_count: view.messages.length,
        bad_line_count: 0,
        capabilities: {
          discover: true,
          read_history: true,
          native_resume_supported: true,
          muxlayer_resume: !view.turn_running,
          muxlayer_attach: true,
          muxlayer_submit: !view.turn_running,
          muxlayer_steer: view.turn_running,
          muxlayer_interrupt: view.turn_running,
          muxlayer_approval: Boolean(view.approval),
          muxlayer_clarification: Boolean(view.clarification),
        },
      });
      setShowCreate(false);
      setReload((value) => value + 1);
    } catch (error) {
      const appError = error as api.AppError;
      if (appError.code !== "LEVELER_OUTCOME_UNKNOWN")
        createRequest.current = "";
      setControlError(appError.message || t("sessions.read_error"));
    }
  };

  const addSocket = async () => {
    const socket = customSocket.trim();
    if (!socket) return;
    try {
      const probe = await api.sessionLevelerAddSocket(
        socket,
        customWorkspace.trim()
      );
      setControlError(
        probe.online ? null : probe.error || t("sessions.runtime_offline")
      );
      setReload((value) => value + 1);
    } catch (error) {
      reportControl(error);
    }
  };

  const blocking = errors.filter(isBlocking);
  const absent = (scan?.agents ?? []).filter(
    (note) => note.availability === "absent"
  );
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
        <button
          type="button"
          onClick={() => setShowCreate((value) => !value)}
          className="rounded-md border border-border bg-card-secondary px-2.5 py-1.5 text-xs text-text-secondary hover:text-text-primary"
        >
          {t("sessions.leveler_new")}
        </button>
      </div>

      {showCreate ? (
        <form
          className="flex flex-col gap-2 rounded-lg border border-border p-3"
          onSubmit={(event) => {
            event.preventDefault();
            void createSession();
          }}
        >
          <label className="flex flex-col gap-1 text-xs text-text-secondary">
            {t("sessions.leveler_workspace")}
            <input
              value={draftWorkspace}
              onChange={(event) => setDraftWorkspace(event.target.value)}
              list="leveler-workspaces"
              className="rounded-md border border-border bg-card-secondary px-2 py-1.5 text-xs text-text-primary outline-none focus:border-accent"
            />
            <datalist id="leveler-workspaces">
              {projects.map((item) => (
                <option key={item} value={item} />
              ))}
            </datalist>
          </label>
          <label className="flex flex-col gap-1 text-xs text-text-secondary">
            {t("sessions.leveler_collaboration")}
            <select
              aria-label={t("sessions.leveler_collaboration")}
              value={collaboration}
              onChange={(event) => setCollaboration(event.target.value)}
              className="rounded-md border border-border bg-card-secondary px-2 py-1.5 text-xs text-text-primary outline-none focus:border-accent"
            >
              <option value="chat">{t("sessions.leveler_chat")}</option>
              <option value="plan">{t("sessions.leveler_plan")}</option>
              <option value="goal">{t("sessions.leveler_goal")}</option>
            </select>
          </label>
          <label className="flex flex-col gap-1 text-xs text-text-secondary">
            {t("sessions.leveler_instruction")}
            <textarea
              value={draftInstruction}
              onChange={(event) => setDraftInstruction(event.target.value)}
              rows={3}
              className="rounded-md border border-border bg-card-secondary px-2 py-1.5 text-xs text-text-primary outline-none focus:border-accent"
            />
          </label>
          <button
            type="submit"
            className="self-start rounded-md border border-border px-2.5 py-1.5 text-xs text-text-secondary hover:text-text-primary"
          >
            {t("sessions.leveler_create")}
          </button>
        </form>
      ) : null}

      <button
        type="button"
        onClick={() => setShowSocket((value) => !value)}
        className="self-start text-xs text-text-muted hover:text-text-secondary"
      >
        {t("sessions.leveler_custom_socket")}
      </button>
      {showSocket ? (
        <form
          className="flex flex-col gap-2 rounded-lg border border-border p-3"
          onSubmit={(event) => {
            event.preventDefault();
            void addSocket();
          }}
        >
          <input
            aria-label={t("sessions.leveler_socket_path")}
            value={customSocket}
            onChange={(event) => setCustomSocket(event.target.value)}
            placeholder={t("sessions.leveler_socket_path")}
            className="rounded-md border border-border bg-card-secondary px-2 py-1.5 text-xs text-text-primary outline-none focus:border-accent"
          />
          <input
            aria-label={t("sessions.leveler_workspace")}
            value={customWorkspace}
            onChange={(event) => setCustomWorkspace(event.target.value)}
            placeholder={t("sessions.leveler_workspace")}
            className="rounded-md border border-border bg-card-secondary px-2 py-1.5 text-xs text-text-primary outline-none focus:border-accent"
          />
          <button
            type="submit"
            className="self-start rounded-md border border-border px-2.5 py-1.5 text-xs text-text-secondary hover:text-text-primary"
          >
            {t("sessions.leveler_add_socket")}
          </button>
        </form>
      ) : null}

      {absent.map((note) => (
        <p key={note.agent} className="text-xs text-text-muted">
          {t("sessions.absent_note").replace(
            "{agent}",
            agentLabel(note.agent, t)
          )}
        </p>
      ))}

      {blocking.length > 0 && (
        <div className="rounded-md border border-error/30 bg-error-soft px-3 py-2 text-xs text-error">
          <p className="font-medium">{t("sessions.error_title")}</p>
          <ul className="mt-1 space-y-1">
            {blocking.slice(0, 5).map((error) => (
              <li key={`${error.agent}:${error.path}`}>
                {agentLabel(error.agent, t)} ·{" "}
                {statusLabel("sessions.availability", error.availability, t)}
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
                const active = selected
                  ? sessionKey(selected) === sessionKey(item)
                  : false;
                const live =
                  item.runtime_verified && item.runtime_status === "running";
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
                      <span className="truncate text-xs text-text-secondary">
                        {item.project}
                      </span>
                      <span className="flex flex-wrap gap-x-3 gap-y-1 text-[11px] text-text-muted">
                        <span>{item.updated_at || "—"}</span>
                        <span>
                          {statusLabel(
                            "sessions.read_status",
                            item.read_status,
                            t
                          )}
                        </span>
                        <span>
                          {t("sessions.recorded_status")}:{" "}
                          {statusLabel(
                            "sessions.history_status",
                            item.native_history_status,
                            t
                          )}
                        </span>
                        {live ? (
                          <span data-testid="live-running">
                            {t("sessions.runtime_running")}
                          </span>
                        ) : item.agent === "codeleveler" &&
                          item.runtime_verified &&
                          item.runtime_status !== "unknown" ? (
                          <span>{connectionLabel(item.runtime_status, t)}</span>
                        ) : null}
                        {item.agent === "codeleveler" &&
                        item.capabilities.muxlayer_approval ? (
                          <span>{t("sessions.leveler_waiting_approval")}</span>
                        ) : null}
                        {item.agent === "codeleveler" &&
                        item.capabilities.muxlayer_clarification ? (
                          <span>
                            {t("sessions.leveler_waiting_clarification")}
                          </span>
                        ) : null}
                        {item.agent === "codeleveler" &&
                        item.runtime_verified &&
                        item.runtime_status === "offline" ? (
                          <span>{t("sessions.leveler_history_resumable")}</span>
                        ) : null}
                        {item.conflict ? (
                          <span>{t("sessions.source_conflict")}</span>
                        ) : null}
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
                disabled={loadingMore}
                onClick={() => void loadMore()}
                className="flex w-full items-center justify-center gap-2 border-t border-border px-3 py-2 text-xs text-text-secondary hover:text-text-primary disabled:opacity-60"
              >
                {loadingMore ? (
                  <Loader2 className="h-3.5 w-3.5 animate-spin" />
                ) : null}
                {t("sessions.load_more")}
              </button>
            ) : null}
          </div>

          <aside className="min-h-0 overflow-y-auto rounded-lg border border-border p-3">
            {!selected ? (
              <p className="text-xs text-text-muted">{t("sessions.select")}</p>
            ) : (
              <SessionDetail
                key={sessionKey(selected)}
                item={selected}
                history={history}
                latest={latest}
                earlier={earlier}
                reading={reading}
                loadingEarlier={loadingEarlier}
                live={selected.agent === "codeleveler" ? live : null}
                controlError={
                  selected.agent === "codeleveler" ? controlError : null
                }
                onEarlier={() => void loadEarlier()}
                onSend={sendLive}
                onInterrupt={() => void interruptLive()}
                onOpen={() => void openRuntime()}
                onContinue={() => void continueTask()}
                onApproval={(requestId, decision) =>
                  void resolveApproval(requestId, decision)
                }
                onClarify={(requestId, answers) =>
                  void answerClarification(requestId, answers)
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
  latest,
  earlier,
  reading,
  loadingEarlier,
  live,
  controlError,
  onEarlier,
  onSend,
  onInterrupt,
  onOpen,
  onContinue,
  onApproval,
  onClarify,
}: {
  item: SessionListItem;
  history: SessionReadPage | null;
  latest: HistoryMessage[];
  earlier: HistoryMessage[];
  reading: boolean;
  loadingEarlier: boolean;
  live: LiveSessionView | null;
  controlError: string | null;
  onEarlier: () => void;
  onSend: (content: string) => Promise<boolean>;
  onInterrupt: () => void;
  onOpen: () => void;
  onContinue: () => void;
  onApproval: (requestId: string, decision: string) => void;
  onClarify: (requestId: string, answers: string[]) => void;
}) {
  const { t } = useI18n();
  const [draft, setDraft] = useState("");
  const [answer, setAnswer] = useState("");
  const running = Boolean(live?.runtime_online && live.turn_running);
  const codeleveler = item.agent === "codeleveler";
  const showLiveBody = Boolean(live);
  const historyMessages = showLiveBody ? earlier : [...earlier, ...latest];
  const canLoadEarlier =
    Boolean(history?.older_cursor) && (!live || live.omitted_turns > 0);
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
          {t("sessions.recorded_status")}:{" "}
          {statusLabel(
            "sessions.history_status",
            history?.native_history_status ?? item.native_history_status,
            t
          )}
        </p>
        <p className="mt-1 text-[11px] text-text-muted">
          {t("sessions.recorded_note")}
        </p>
        {running ? (
          <p data-testid="live-running" className="mt-1 text-[11px] text-info">
            {t("sessions.runtime_running")}
          </p>
        ) : live ? (
          <p className="mt-1 text-[11px] text-text-muted">
            {connectionLabel(live.connection, t)}
          </p>
        ) : (
          <p className="mt-1 text-[11px] text-text-muted">
            {t("sessions.runtime_unknown")}
          </p>
        )}
        {live?.goal ? (
          <p className="mt-1 text-[11px] text-text-secondary">
            {t("sessions.leveler_goal")}: {live.goal}
          </p>
        ) : null}
        {live && live.plan_steps.length > 0 ? (
          <details className="mt-1">
            <summary className="cursor-pointer text-[11px] text-text-secondary">
              {t("sessions.leveler_plan_open")} · {live.plan_steps.length}
            </summary>
            <ol className="mt-1 space-y-1">
              {live.plan_steps.map((step, index) => (
                <li
                  key={`${step.description}:${index}`}
                  className="text-[11px] text-text-muted"
                >
                  {step.status ? `${step.status} · ` : ""}
                  {step.description}
                </li>
              ))}
            </ol>
          </details>
        ) : null}
        {live && live.background.length > 0 ? (
          <ul className="mt-1 space-y-1">
            {live.background.map((task) => (
              <li key={task.task_id} className="text-[11px] text-text-muted">
                {t("sessions.leveler_background")}: {task.label || task.task_id}{" "}
                · {task.state}
              </li>
            ))}
          </ul>
        ) : null}
      </div>
      {controlError ? (
        <p className="rounded-md border border-error/30 bg-error-soft px-2 py-1.5 text-xs text-error">
          {controlError}
        </p>
      ) : null}
      {live?.missed_deltas ? (
        <p className="text-[11px] text-text-muted">
          {t("sessions.leveler_missed")}
        </p>
      ) : null}
      {history?.error ? (
        <p className="rounded-md border border-error/30 bg-error-soft px-2 py-1.5 text-xs text-error">
          {t("sessions.read_error")}: {history.error}
        </p>
      ) : null}
      {history?.read_status === "partial" ? (
        <p className="text-[11px] text-text-muted">{t("sessions.partial")}</p>
      ) : null}
      {canLoadEarlier ? (
        <button
          type="button"
          disabled={loadingEarlier}
          onClick={onEarlier}
          className="flex items-center gap-1.5 self-start rounded-md border border-border px-2 py-1 text-xs text-text-secondary hover:text-text-primary disabled:opacity-60"
        >
          {loadingEarlier ? <Loader2 className="h-3 w-3 animate-spin" /> : null}
          {t("sessions.load_earlier")}
        </button>
      ) : null}
      {reading ? (
        <p className="text-xs text-text-muted">{t("sessions.loading")}</p>
      ) : historyMessages.length === 0 && !showLiveBody ? (
        <p className="text-xs text-text-muted">{t("sessions.no_messages")}</p>
      ) : (
        <ol className="space-y-2">
          {historyMessages.map((message, index) => (
            <HistoryRow key={`${message.id}:${index}`} message={message} />
          ))}
          {showLiveBody
            ? live?.messages.map((message) => (
                <li
                  key={message.key}
                  className="rounded-md bg-card-secondary px-2.5 py-2"
                >
                  <p className="text-[11px] text-text-muted">
                    {roleLabel(message.role, t)}
                  </p>
                  {message.text ? (
                    <p className="mt-1 whitespace-pre-wrap break-words text-xs text-text-primary">
                      {message.text}
                      {message.streaming ? "…" : ""}
                    </p>
                  ) : null}
                  {message.tool_name || message.tool_detail ? (
                    <details className="mt-1">
                      <summary className="cursor-pointer text-[11px] text-text-secondary">
                        {t("sessions.tool")}
                        {message.tool_name ? `: ${message.tool_name}` : ""}
                      </summary>
                      {message.tool_detail ? (
                        <pre className="mt-1 max-h-40 overflow-auto whitespace-pre-wrap break-words text-[11px] text-text-muted">
                          {clip(message.tool_detail, 2000)}
                          {message.tool_detail.length > 2000
                            ? ` (${t("sessions.truncated")})`
                            : ""}
                        </pre>
                      ) : null}
                    </details>
                  ) : null}
                </li>
              ))
            : null}
        </ol>
      )}
      {codeleveler && live?.approval ? (
        <div className="rounded-md border border-border p-2">
          <p className="text-[11px] text-text-secondary">
            {live.approval.tool || live.approval.summary}
          </p>
          {live.approval.command ? (
            <pre className="mt-1 max-h-24 overflow-auto whitespace-pre-wrap text-[11px] text-text-muted">
              {clip(live.approval.command, 500)}
            </pre>
          ) : null}
          {live.approval.risks.length > 0 ? (
            <p className="mt-1 text-[11px] text-text-muted">
              {live.approval.risks.join(" · ")}
            </p>
          ) : null}
          <div className="mt-2 flex flex-wrap gap-1">
            {live.approval.options.map((option) => (
              <button
                key={option}
                type="button"
                onClick={() =>
                  onApproval(live.approval?.request_id || "", option)
                }
                className="rounded-md border border-border px-2 py-1 text-[11px] text-text-secondary hover:text-text-primary"
              >
                {option}
              </button>
            ))}
          </div>
        </div>
      ) : null}
      {codeleveler && live?.clarification ? (
        <form
          className="rounded-md border border-border p-2"
          onSubmit={(event) => {
            event.preventDefault();
            const answers = answer.trim() ? [answer.trim()] : [];
            if (answers.length === 0) return;
            onClarify(live.clarification?.request_id || "", answers);
            setAnswer("");
          }}
        >
          <p className="text-[11px] text-text-secondary">
            {live.clarification.question}
          </p>
          <div className="mt-2 flex flex-wrap gap-1">
            {live.clarification.options.map((option) => (
              <button
                key={option}
                type="button"
                onClick={() =>
                  onClarify(live.clarification?.request_id || "", [option])
                }
                className="rounded-md border border-border px-2 py-1 text-[11px] text-text-secondary hover:text-text-primary"
              >
                {option}
              </button>
            ))}
          </div>
          <input
            value={answer}
            onChange={(event) => setAnswer(event.target.value)}
            className="mt-2 w-full rounded-md border border-border bg-card-secondary px-2 py-1.5 text-xs text-text-primary outline-none focus:border-accent"
          />
          <button
            type="submit"
            className="mt-2 rounded-md border border-border px-2 py-1 text-[11px] text-text-secondary hover:text-text-primary"
          >
            {t("sessions.leveler_answer")}
          </button>
        </form>
      ) : null}
      {codeleveler ? (
        <div className="flex flex-col gap-2">
          {live?.runtime_online && !live.turn_running ? (
            <button
              type="button"
              onClick={onOpen}
              className="self-start rounded-md border border-border px-2 py-1 text-xs text-text-secondary hover:text-text-primary"
            >
              {t("sessions.leveler_open")}
            </button>
          ) : null}
          {!live ? (
            <button
              type="button"
              onClick={onOpen}
              className="self-start rounded-md border border-border px-2 py-1 text-xs text-text-secondary hover:text-text-primary"
            >
              {t("sessions.leveler_open")}
            </button>
          ) : null}
          {live?.resumable_task ? (
            <button
              type="button"
              onClick={onContinue}
              className="self-start rounded-md border border-border px-2 py-1 text-xs text-text-secondary hover:text-text-primary"
            >
              {t("sessions.leveler_continue")}
            </button>
          ) : null}
          {live?.runtime_online ? (
            <form
              className="flex flex-col gap-2"
              onSubmit={(event) => {
                event.preventDefault();
                const content = draft.trim();
                if (!content) return;
                void onSend(content).then((accepted) => {
                  if (accepted) setDraft("");
                });
              }}
            >
              <textarea
                value={draft}
                onChange={(event) => setDraft(event.target.value)}
                rows={3}
                className="rounded-md border border-border bg-card-secondary px-2 py-1.5 text-xs text-text-primary outline-none focus:border-accent"
              />
              <div className="flex gap-2">
                <button
                  type="submit"
                  className="rounded-md border border-border px-2 py-1 text-xs text-text-secondary hover:text-text-primary"
                >
                  {running
                    ? t("sessions.leveler_steer")
                    : t("sessions.leveler_send")}
                </button>
                {running ? (
                  <button
                    type="button"
                    onClick={onInterrupt}
                    className="rounded-md border border-border px-2 py-1 text-xs text-text-secondary hover:text-text-primary"
                  >
                    {t("sessions.leveler_interrupt")}
                  </button>
                ) : null}
              </div>
            </form>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

function HistoryRow({ message }: { message: HistoryMessage }) {
  const { t } = useI18n();
  return (
    <li className="rounded-md bg-card-secondary px-2.5 py-2">
      <p className="text-[11px] text-text-muted">
        {roleLabel(message.role, t)}
      </p>
      {message.text ? (
        <p className="mt-1 whitespace-pre-wrap break-words text-xs text-text-primary">
          {message.text}
          {message.text_truncated ? (
            <span className="text-text-muted">
              {" "}
              ({t("sessions.truncated")})
            </span>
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
  );
}
