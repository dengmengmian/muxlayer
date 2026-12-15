// 有几个会话在等用户。侧栏常驻显示，所以只取一条列表项，数字来自后端的全量统计。
import { create } from "zustand";
import * as api from "@/lib/api";
import type { SessionListPage } from "@/lib/bindings";

interface SessionAttentionStore {
  /// 还没读到时为空，不当成 0。
  total: number | null;
  refresh: () => Promise<void>;
  /// 会话页刚读过列表，直接用它的数字，不再多读一次。
  accept: (page: SessionListPage) => void;
}

export const useSessionAttention = create<SessionAttentionStore>()((set) => {
  let latest = 0;
  return {
    total: null,
    refresh: async () => {
      const mine = ++latest;
      try {
        const page = await api.sessionList({ limit: 1 });
        if (mine === latest) set({ total: page.attention_total });
      } catch {
        // 角标是提醒，不是报错的地方：保留上一次的数字，会话页自己会说读取失败。
      }
    },
    accept: (page) => {
      latest += 1;
      set({ total: page.attention_total });
    },
  };
});
