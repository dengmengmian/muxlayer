// 线路的实时状态。后端在请求开始、切换、结束时推一个事件，收到后重新读取；
// 冷却到点这类没有事件的变化靠低频轮询兜底。
import { create } from "zustand";
import * as api from "@/lib/api";
import type { LineOverview } from "@/lib/bindings";

interface LinesStore {
  value: LineOverview | null;
  error: string | null;
  refresh: () => Promise<void>;
}

export const useLines = create<LinesStore>()((set) => {
  let running: Promise<void> | null = null;
  let again = false;

  const load = async () => {
    do {
      again = false;
      try {
        set({ value: await api.getLineOverview(), error: null });
      } catch (reason) {
        set({ error: (reason as api.AppError).message });
      }
    } while (again);
  };

  return {
    value: null,
    error: null,
    // 读取途中又来了变化：读完再读一次，而不是并发多次、让旧结果盖掉新结果。
    refresh: () => {
      if (running) {
        again = true;
        return running;
      }
      running = load().finally(() => {
        running = null;
      });
      return running;
    },
  };
});

export function activeRequestCount(value: LineOverview | null): number | null {
  if (!value) return null;
  return value.lines.reduce(
    (sum, line) => sum + line.active.length,
    value.unassigned_active.length
  );
}
