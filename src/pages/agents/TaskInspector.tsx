import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "@/lib/api";
import { MarkdownContent } from "@/components/common/MarkdownContent";
import { toast } from "@/components/common/Toast";
import {
  Button,
  Dot,
  Inspector,
  InspectorSection,
  LoadFailed,
  Loading,
  useConfirm,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { usePolling } from "@/lib/usePolling";
import { formatTimestamp } from "@/lib/utils";
import type {
  AgentEventRecord,
  AgentGatewayTaskDetail,
  ApprovalRequestRecord,
  TaskTreeResponse,
} from "@/lib/bindings";
import { ApprovalCard } from "./ApprovalsPanel";
import { Info, Technical } from "./Info";
import {
  agentErrorText,
  isActive,
  taskDuration,
  taskErrorKey,
  taskStatus,
} from "./model";
import { shortDuration } from "./time";

const REFRESH_MS = 3000;
const SECOND = 1000;
const FIELD =
  "w-full rounded-md border border-border bg-input px-2.5 py-1.5 text-sm";

function formatBytes(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/// 一个任务的全部：交代了什么、答了什么、为什么没完成、改了什么、
/// 子任务/审批/事件，以及运行中 Steer 与继续原 Session。
export function TaskInspector({
  taskId,
  agentName,
  onSelectTask,
  onChanged,
  onClose,
}: {
  taskId: string;
  /// 详情接口不带执行者，从列表里知道的就显示。
  agentName: string | null;
  onSelectTask?: (taskId: string, agent?: string) => void;
  onChanged?: () => void;
  onClose: () => void;
}) {
  const { t, locale } = useI18n();
  const [ask, dialog] = useConfirm();
  const [task, setTask] = useState<AgentGatewayTaskDetail | null>(null);
  const [error, setError] = useState<api.AppError | null>(null);
  const [approvals, setApprovals] = useState<ApprovalRequestRecord[]>([]);
  const [tree, setTree] = useState<TaskTreeResponse | null>(null);
  const [events, setEvents] = useState<AgentEventRecord[]>([]);
  const [showDiff, setShowDiff] = useState(false);
  const [steerText, setSteerText] = useState("");
  const [steerMode, setSteerMode] = useState("auto");
  const [steerBusy, setSteerBusy] = useState(false);
  const [continueText, setContinueText] = useState("");
  const [continueBusy, setContinueBusy] = useState(false);
  const ticket = useRef(0);

  const load = useCallback(async () => {
    const mine = ++ticket.current;
    try {
      const next = await api.getAgentGatewayTask(taskId);
      if (mine !== ticket.current) return;
      setTask(next);
      setError(null);
      if (!isActive(next.state)) onChanged?.();
      try {
        const list = await api.listAgentGatewayApprovals(taskId, null);
        if (mine === ticket.current)
          setApprovals(Array.isArray(list) ? list : []);
      } catch {
        /* history is best-effort */
      }
      try {
        const root = next.root_task_id ?? next.task_id;
        const fetched = await api.getAgentGatewayTaskTree(root);
        if (mine === ticket.current && fetched && Array.isArray(fetched.tasks))
          setTree(fetched);
      } catch {
        /* tree is best-effort */
      }
      try {
        const page = await api.getAgentGatewayTaskEvents(taskId, 0, 80);
        if (mine === ticket.current && page && Array.isArray(page.events))
          setEvents(page.events);
      } catch {
        /* events are best-effort */
      }
    } catch (reason) {
      if (mine === ticket.current) setError(reason as api.AppError);
    }
  }, [taskId, onChanged]);
  useEffect(() => void load(), [load]);
  const isRunning = task !== null && isActive(task.state);
  const poll = useCallback(() => {
    if (isRunning) void load();
  }, [isRunning, load]);
  usePolling(poll, REFRESH_MS);

  const worker = agentName ?? t("agents.task.cancel_worker_fallback");
  const cancel = () =>
    ask({
      title: t("agents.task.cancel_title"),
      body: t("agents.task.cancel_body", { name: worker }),
      confirmLabel: t("agents.task.cancel_yes"),
      danger: true,
      run: async () => {
        try {
          const next = await api.cancelAgentGatewayTask(taskId);
          ticket.current += 1;
          setTask(next);
          onChanged?.();
          if (isActive(next.state)) {
            toast("success", t("agents.task.cancel_sent"));
          }
        } catch (reason) {
          const failure = reason as api.AppError;
          throw { ...failure, message: agentErrorText(failure, t) };
        }
      },
    });

  const sendSteer = async () => {
    if (!steerText.trim()) return;
    setSteerBusy(true);
    try {
      const result = await api.steerAgentGatewayTask(
        taskId,
        steerText.trim(),
        steerMode
      );
      toast(
        "success",
        t("agents.task.steer_accepted", {
          status: t(`agents.control_status.${result.status}`, result.status),
        })
      );
      setSteerText("");
      void load();
    } catch (reason) {
      toast("error", agentErrorText(reason as api.AppError, t));
    } finally {
      setSteerBusy(false);
    }
  };

  const sendContinue = async () => {
    if (!task || !continueText.trim()) return;
    setContinueBusy(true);
    try {
      const next = await api.continueAgentGatewayTask(
        task.session_id,
        continueText.trim(),
        null
      );
      toast("success", t("agents.task.continue_created"));
      setContinueText("");
      if (onSelectTask) onSelectTask(next.task_id);
      else void load();
      onChanged?.();
    } catch (reason) {
      toast("error", agentErrorText(reason as api.AppError, t));
    } finally {
      setContinueBusy(false);
    }
  };

  if (!task) {
    return (
      <Inspector title={t("agents.task")} onClose={onClose}>
        {error ? (
          <LoadFailed
            title={
              error.code === "NOT_FOUND" ? t("agents.task.gone") : undefined
            }
            message={error.message}
            onRetry={() => void load()}
          />
        ) : (
          <Loading />
        )}
      </Inspector>
    );
  }

  const status = taskStatus(task);
  const duration = taskDurationNow(task);
  const pendingApprovals = approvals.filter(
    (approval) => (approval.status ?? "pending") === "pending"
  );
  const changes = task.changes;
  const files = changes?.files ?? [];
  const terminal = !isActive(task.state);

  return (
    <Inspector
      title={t("agents.task")}
      subtitle={
        <span className="flex items-center gap-2">
          <Dot tone={status.tone} />
          {t(status.key)}
        </span>
      }
      onClose={onClose}
      actions={
        isRunning &&
        !task.cancel_requested && (
          <Button kind="danger" onClick={cancel}>
            {t("agents.task.cancel")}
          </Button>
        )
      }
    >
      <InspectorSection title={t("agents.task.prompt")}>
        <p className="max-h-60 overflow-y-auto whitespace-pre-wrap text-text-secondary [overflow-wrap:anywhere]">
          {task.prompt}
        </p>
      </InspectorSection>

      {pendingApprovals.length > 0 && (
        <InspectorSection title={t("agents.task.approval_pending")}>
          <div className="flex flex-col gap-2">
            {pendingApprovals.map((approval) => (
              <ApprovalCard
                key={approval.approval_id}
                approval={approval}
                onResponded={() => void load()}
              />
            ))}
          </div>
        </InspectorSection>
      )}

      {task.error &&
        !(
          task.state === "cancelled" && task.error.code === "task_cancelled"
        ) && (
          <InspectorSection title={t("agents.task.error")}>
            <p>{t(taskErrorKey(task.error))}</p>
            <Technical lines={[task.error.message]} />
          </InspectorSection>
        )}

      {(task.final_answer || isRunning) && (
        <InspectorSection title={t("agents.task.answer")}>
          {task.final_answer ? (
            <div className="min-w-0 [overflow-wrap:anywhere]">
              <MarkdownContent content={task.final_answer} />
            </div>
          ) : (
            <p className="text-text-muted">{t("agents.task.no_answer")}</p>
          )}
        </InspectorSection>
      )}

      <InspectorSection title={t("agents.task.changes")}>
        {files.length > 0 ? (
          <div className="flex min-w-0 flex-col gap-2">
            <p className="text-xs text-text-muted">
              +{changes?.additions ?? 0} −{changes?.deletions ?? 0}
              {changes?.base_commit
                ? ` · base ${changes.base_commit.slice(0, 12)}`
                : ""}
            </p>
            {changes?.diff_truncated && (
              <p className="text-xs text-warn">
                {t("agents.task.diff_truncated")}
              </p>
            )}
            <ul className="flex flex-col gap-1 text-xs">
              {files.map((file) => (
                <li key={file.path} className="flex min-w-0 items-center gap-2">
                  <span className="w-20 flex-none text-text-muted">
                    {t(`agents.changes.status.${file.status}`)}
                  </span>
                  <code
                    className="min-w-0 truncate font-mono"
                    title={
                      file.old_path
                        ? `${file.path} ← ${file.old_path}`
                        : file.path
                    }
                  >
                    {file.path}
                    {file.old_path ? ` ← ${file.old_path}` : ""}
                  </code>
                  <span className="ml-auto flex-none tabular-nums text-text-secondary">
                    {file.binary
                      ? `${t("agents.changes.binary")}${
                          file.size_bytes != null
                            ? ` · ${formatBytes(file.size_bytes)}`
                            : ""
                        }`
                      : `+${file.additions} −${file.deletions}`}
                  </span>
                </li>
              ))}
            </ul>
            {changes?.note && (
              <p className="text-xs text-text-muted">{changes.note}</p>
            )}
            {changes?.diff && (
              <>
                <Button onClick={() => setShowDiff((value) => !value)}>
                  {t(
                    showDiff ? "agents.task.hide_diff" : "agents.task.show_diff"
                  )}
                </Button>
                {showDiff && (
                  <pre className="max-h-80 overflow-auto whitespace-pre rounded-md border border-border bg-input p-2 font-mono text-[11px]">
                    {changes.diff}
                  </pre>
                )}
              </>
            )}
          </div>
        ) : (
          <p className="text-text-muted">{t("agents.task.changes.empty")}</p>
        )}
      </InspectorSection>

      {isRunning && (
        <InspectorSection title={t("agents.task.controls")}>
          <div className="flex flex-col gap-2">
            <textarea
              className={`${FIELD} min-h-16`}
              value={steerText}
              placeholder={t("agents.task.continue_placeholder")}
              onChange={(event) => setSteerText(event.target.value)}
            />
            <div className="flex flex-wrap items-center gap-2">
              <select
                className="rounded-md border border-border bg-input px-2 py-1 text-xs"
                value={steerMode}
                onChange={(event) => setSteerMode(event.target.value)}
              >
                <option value="auto">{t("agents.task.steer_mode.auto")}</option>
                <option value="steer">
                  {t("agents.task.steer_mode.steer")}
                </option>
                <option value="follow_up">
                  {t("agents.task.steer_mode.follow_up")}
                </option>
              </select>
              <Button
                kind="primary"
                busy={steerBusy}
                onClick={() => void sendSteer()}
              >
                {t("agents.task.steer_send")}
              </Button>
            </div>
          </div>
        </InspectorSection>
      )}

      {terminal && (
        <InspectorSection title={t("agents.task.continue")}>
          <div className="flex flex-col gap-2">
            <textarea
              className={`${FIELD} min-h-16`}
              value={continueText}
              placeholder={t("agents.task.continue_placeholder")}
              onChange={(event) => setContinueText(event.target.value)}
            />
            <Button
              kind="primary"
              busy={continueBusy}
              onClick={() => void sendContinue()}
            >
              {t("agents.task.continue_send")}
            </Button>
          </div>
        </InspectorSection>
      )}

      {tree && tree.tasks.length > 1 && (
        <InspectorSection title={t("agents.task.tree")}>
          <ul className="flex flex-col gap-1 text-xs">
            {tree.tasks.map((node) => (
              <li
                key={node.task_id}
                style={{
                  paddingLeft: `${(node.delegation_depth ?? 0) * 12}px`,
                }}
              >
                <button
                  type="button"
                  className="link text-left font-mono"
                  onClick={() => onSelectTask?.(node.task_id, node.agent)}
                >
                  {node.agent} · {t(`agents.task.${node.state}`)} ·{" "}
                  {node.task_id.slice(0, 8)}
                </button>
                {node.worktree_path && (
                  <span className="break-all text-text-muted">
                    {" "}
                    · {node.worktree_path}
                  </span>
                )}
              </li>
            ))}
          </ul>
        </InspectorSection>
      )}

      <InspectorSection title={t("agents.task.events")}>
        {events.length === 0 ? (
          <p className="text-text-muted">{t("agents.task.events.empty")}</p>
        ) : (
          <ul className="flex max-h-60 flex-col gap-1 overflow-y-auto text-xs">
            {events.slice(-40).map((event) => (
              <li key={event.event_id} className="min-w-0">
                <span className="text-text-muted">
                  #{event.seq} {event.kind}
                </span>{" "}
                <span className="[overflow-wrap:anywhere]">
                  {typeof event.payload === "string"
                    ? event.payload
                    : JSON.stringify(event.payload).slice(0, 240)}
                </span>
              </li>
            ))}
          </ul>
        )}
      </InspectorSection>

      <InspectorSection title={t("agents.task.info")}>
        <Info
          items={[
            {
              label: t("agents.task.agent"),
              value: agentName ?? t("agents.task.cancel_worker_fallback"),
            },
            {
              label: t("agents.task.info.permission"),
              value: t(
                `agents.permission.${task.permission ?? "read_only"}`,
                task.permission ?? "read_only"
              ),
            },
            {
              label: t("agents.task.info.workspace"),
              value: `${t(
                `agents.workspace_mode.${task.workspace_mode ?? "current"}`,
                task.workspace_mode ?? "current"
              )}${task.workspace_id ? ` · ${task.workspace_id}` : ""}`,
            },
            ...(task.worktree_path
              ? [
                  {
                    label: t("agents.task.info.worktree"),
                    value: task.worktree_path,
                    copy: task.worktree_path,
                  },
                ]
              : []),
            ...(task.parent_task_id
              ? [
                  {
                    label: t("agents.task.info.parent"),
                    value: task.parent_task_id,
                    copy: task.parent_task_id,
                  },
                ]
              : []),
            ...(task.root_task_id
              ? [
                  {
                    label: t("agents.task.info.root"),
                    value: task.root_task_id,
                    copy: task.root_task_id,
                  },
                ]
              : []),
            {
              label: t("agents.task.info.depth"),
              value: String(task.delegation_depth ?? 0),
            },
            ...(task.model
              ? [{ label: t("agents.task.info.model"), value: task.model }]
              : []),
            ...(task.provider
              ? [
                  {
                    label: t("agents.task.info.provider"),
                    value: task.provider,
                  },
                ]
              : []),
            {
              label: t("agents.task.created"),
              value: formatTimestamp(
                task.started_at ?? task.created_at,
                locale
              ),
            },
            {
              label: t(isRunning ? "agents.task.elapsed" : "agents.task.took"),
              value: duration !== null && t(...shortDuration(duration)),
            },
            {
              label: t("agents.task.limit"),
              value: task.timeout_secs
                ? t(...shortDuration(task.timeout_secs * SECOND))
                : t("agents.task.no_limit"),
            },
            {
              label: t("agents.task.id"),
              value: task.task_id,
              copy: task.task_id,
            },
            {
              label: t("agents.task.session"),
              value: task.session_id,
              copy: task.session_id,
            },
          ]}
        />
      </InspectorSection>
      {dialog}
    </Inspector>
  );
}

const taskDurationNow = (task: AgentGatewayTaskDetail) =>
  taskDuration(task, Date.now());
