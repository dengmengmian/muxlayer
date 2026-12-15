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
import type { AgentGatewayTaskDetail } from "@/lib/bindings";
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

/// 一个任务的全部：交代了什么、答了什么、为什么没完成、时限和编号。
export function TaskInspector({
  taskId,
  agentName,
  onClose,
}: {
  taskId: string;
  /// 详情接口不带执行者，从列表里知道的就显示。
  agentName: string | null;
  onClose: () => void;
}) {
  const { t, locale } = useI18n();
  const [ask, dialog] = useConfirm();
  const [task, setTask] = useState<AgentGatewayTaskDetail | null>(null);
  const [error, setError] = useState<api.AppError | null>(null);
  const ticket = useRef(0);

  const load = useCallback(async () => {
    const mine = ++ticket.current;
    try {
      const next = await api.getAgentGatewayTask(taskId);
      if (mine !== ticket.current) return;
      setTask(next);
      setError(null);
    } catch (reason) {
      if (mine === ticket.current) setError(reason as api.AppError);
    }
  }, [taskId]);
  useEffect(() => void load(), [load]);
  const isRunning = task !== null && isActive(task.state);
  const poll = useCallback(() => {
    if (isRunning) void load();
  }, [isRunning, load]);
  usePolling(poll, REFRESH_MS);

  const worker = agentName ?? t("agents.task.agent");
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
          if (isActive(next.state)) {
            toast("success", t("agents.task.cancel_sent"));
          }
        } catch (reason) {
          const failure = reason as api.AppError;
          throw { ...failure, message: agentErrorText(failure, t) };
        }
      },
    });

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
      {task.error && (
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
      <InspectorSection title={t("agents.task.info")}>
        <Info
          items={[
            { label: t("agents.task.agent"), value: agentName },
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
