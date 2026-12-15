// 编程工具的接入状态。读磁盘上的真实配置，所以只在需要时刷新，不轮询。
import { create } from "zustand";
import * as api from "@/lib/api";
import type { ClientRegistryEntry, ClientStatus } from "@/lib/bindings";

export interface Client {
  entry: ClientRegistryEntry;
  status: ClientStatus;
}

interface ClientsStore {
  value: Client[] | null;
  error: string | null;
  refresh: () => Promise<void>;
}

export const useClients = create<ClientsStore>()((set) => {
  let latest = 0;
  return {
    value: null,
    error: null,
    refresh: async () => {
      const mine = ++latest;
      try {
        const [entries, statuses] = await Promise.all([
          api.listClients(),
          api.getClientStatuses(),
        ]);
        if (mine !== latest) return;
        const value = entries.flatMap((entry) => {
          const status = statuses.find((s) => s.client === entry.id);
          return status ? [{ entry, status }] : [];
        });
        set({ value, error: null });
      } catch (reason) {
        if (mine !== latest) return;
        set({ error: (reason as api.AppError).message });
      }
    },
  };
});

/// Gemini CLI 没有自己的线路，借用 Responses。
export function lineProtocolOf(entry: ClientRegistryEntry): string {
  return entry.protocol === "gemini" ? "openai_responses" : entry.protocol;
}

/// 客户端选用了 MuxLayer（不论配置是否过期）。
export function isConnected(status: ClientStatus): boolean {
  return (
    status.state === "connected" ||
    status.state === "stale_address" ||
    status.state === "stale_token"
  );
}
