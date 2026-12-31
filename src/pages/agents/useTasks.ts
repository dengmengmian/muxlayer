import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "@/lib/api";
import type { AgentGatewayTaskList } from "@/lib/bindings";
import { usePolling } from "@/lib/usePolling";
import { TASK_FILTERS, type TaskFilter } from "./model";

export const TASK_PAGE = 20;
const REFRESH_MS = 5000;

/// 任务列表。服务没开时后端直接读本机记录，所以历史一直看得到。
export function useTasks(
  filter: TaskFilter,
  offset: number,
  refreshSignal = 0
) {
  const [list, setList] = useState<AgentGatewayTaskList | null>(null);
  const [error, setError] = useState<string | null>(null);
  const ticket = useRef(0);

  const refresh = useCallback(async () => {
    const mine = ++ticket.current;
    try {
      const next = await api.listAgentGatewayTasks({
        states: [...TASK_FILTERS[filter]],
        offset,
        limit: TASK_PAGE,
      });
      if (mine !== ticket.current) return;
      setList(next);
      setError(null);
    } catch (reason) {
      if (mine === ticket.current) setError((reason as api.AppError).message);
    }
  }, [filter, offset]);

  useEffect(() => void refresh(), [refresh]);
  const lastSignal = useRef(refreshSignal);
  useEffect(() => {
    if (lastSignal.current === refreshSignal) return;
    lastSignal.current = refreshSignal;
    void refresh();
  }, [refreshSignal, refresh]);
  usePolling(refresh, REFRESH_MS);
  return { list, error, refresh };
}
