import { useEffect, useState } from "react";
import {
  Button,
  Dot,
  LoadFailed,
  Loading,
  Notice,
  Segmented,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { agoMessage } from "@/lib/relativeTime";
import { cn } from "@/lib/utils";
import type { TaskSummary } from "@/lib/bindings";
import {
  TASK_FILTERS,
  taskDuration,
  taskStatus,
  type TaskFilter,
} from "./model";
import { shortDuration } from "./time";
import { TASK_PAGE, useTasks } from "./useTasks";

export function TaskList({
  agentName,
  selectedId,
  onSelect,
  refreshSignal = 0,
}: {
  agentName: (id: string) => string;
  selectedId: string | null;
  onSelect: (task: TaskSummary) => void;
  /// 新建任务后递增，立即刷新列表并回到第一页。
  refreshSignal?: number;
}) {
  const { t } = useI18n();
  const [filter, setFilter] = useState<TaskFilter>("all");
  const [offset, setOffset] = useState(0);
  useEffect(() => {
    setOffset(0);
  }, [refreshSignal]);
  const { list, error, refresh } = useTasks(filter, offset, refreshSignal);
  const page = list?.page;
  const filters = Object.keys(TASK_FILTERS) as TaskFilter[];

  return (
    <section
      aria-label={t("agents.tasks")}
      className="mt-6 border-t border-border py-4"
    >
      <div className="flex flex-wrap items-center gap-3 pb-2">
        <h2 className="flex-1 text-base font-semibold tracking-[-0.02em]">
          {t("agents.tasks")}
        </h2>
        <Segmented
          label={t("agents.tasks")}
          value={filter}
          options={filters.map(
            (value) => [value, t(`agents.tasks.${value}`)] as const
          )}
          onChange={(value) => {
            setFilter(value);
            setOffset(0);
          }}
        />
      </div>
      {!page ? (
        error ? (
          <LoadFailed
            title={t("agents.tasks.failed")}
            message={error}
            onRetry={() => void refresh()}
          />
        ) : (
          <Loading className="px-0" />
        )
      ) : (
        <>
          {error && (
            <Notice tone="warn">{t("agents.tasks.stale", { error })}</Notice>
          )}
          {page.tasks.length === 0 && (
            <p className="py-3 text-text-muted">
              {t(
                filter === "all"
                  ? "agents.tasks.none"
                  : "agents.tasks.none_filtered"
              )}
            </p>
          )}
          <ul className="-mx-2">
            {page.tasks.map((task) => (
              <li key={task.task_id}>
                <TaskRow
                  task={task}
                  agentName={agentName(task.agent)}
                  isSelected={task.task_id === selectedId}
                  onSelect={() => onSelect(task)}
                />
              </li>
            ))}
          </ul>
          {page.total > TASK_PAGE && (
            <div className="flex items-center gap-2 pt-2 text-xs tabular-nums text-text-secondary">
              <span className="flex-1">
                {t("agents.tasks.range", {
                  from: offset + 1,
                  to: offset + page.tasks.length,
                  total: page.total,
                })}
              </span>
              <Button
                disabled={offset === 0}
                onClick={() => setOffset(Math.max(0, offset - TASK_PAGE))}
              >
                {t("agents.tasks.newer")}
              </Button>
              <Button
                disabled={page.next_offset === null}
                onClick={() => setOffset(page.next_offset ?? offset)}
              >
                {t("agents.tasks.older")}
              </Button>
            </div>
          )}
        </>
      )}
    </section>
  );
}

function TaskRow({
  task,
  agentName,
  isSelected,
  onSelect,
}: {
  task: TaskSummary;
  agentName: string;
  isSelected: boolean;
  onSelect: () => void;
}) {
  const { t } = useI18n();
  const status = taskStatus(task);
  const [duration, ago] = timesOf(task);
  return (
    <button
      type="button"
      aria-current={isSelected || undefined}
      aria-label={`${t(status.key)} ${task.prompt_preview} ${agentName} ${task.task_id.slice(0, 8)}`}
      title={task.prompt_preview}
      onClick={onSelect}
      className={cn(
        "flex w-full items-center gap-3 rounded-md px-2 py-1.5 text-left",
        isSelected ? "bg-selected" : "hover:bg-hover"
      )}
    >
      <Dot tone={status.tone} />
      <span className="w-16 flex-none truncate">{t(status.key)}</span>
      <span className="min-w-0 flex-1 truncate">{task.prompt_preview}</span>
      <span className="w-24 flex-none truncate text-xs text-text-secondary">
        {agentName}
      </span>
      <span className="w-16 flex-none text-right text-xs tabular-nums text-text-secondary">
        {duration !== null && t(...shortDuration(duration))}
      </span>
      <span className="w-20 flex-none text-right text-xs tabular-nums text-text-muted">
        {t(...ago)}
      </span>
    </button>
  );
}

function timesOf(task: TaskSummary) {
  const now = Date.now();
  return [taskDuration(task, now), agoMessage(task.created_at, now)] as const;
}
