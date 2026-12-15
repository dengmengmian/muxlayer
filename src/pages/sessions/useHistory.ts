import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "@/lib/api";
import type {
  HistoryMessage,
  SessionListItem,
  SessionReadPage,
} from "@/lib/bindings";
import { isUnknownCreation } from "./model";

const READ_SIZE = 30;

/// 保存在本机的历史。组件按会话重建，所以这里不用处理切换。
export function useHistory(item: SessionListItem) {
  const { agent, native_session_id, namespace } = item;
  const hasHistory = !isUnknownCreation(item);
  const [page, setPage] = useState<SessionReadPage | null>(null);
  const [messages, setMessages] = useState<HistoryMessage[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [isReading, setReading] = useState(hasHistory);
  const [isLoadingEarlier, setLoadingEarlier] = useState(false);
  // 读的是哪一版；列表里的更新时间变了，就提示有新内容。
  const [readVersion, setReadVersion] = useState(item.updated_at);
  const ticket = useRef(0);

  const read = useCallback(
    async (version: string | null) => {
      const mine = ++ticket.current;
      setReading(true);
      try {
        const next = await api.sessionRead({
          agent,
          native_session_id,
          namespace,
          limit: READ_SIZE,
        });
        if (mine !== ticket.current) return;
        setPage(next);
        setMessages(next.messages);
        setReadVersion(version);
        setError(null);
      } catch (reason) {
        if (mine !== ticket.current) return;
        const failure = reason as api.AppError;
        // 刚新建的会话还没进索引，实时内容已经在了，不算读取失败。
        setError(failure.code === "NOT_FOUND" ? null : failure.message);
      } finally {
        if (mine === ticket.current) setReading(false);
      }
    },
    [agent, native_session_id, namespace]
  );

  const firstVersion = useRef(item.updated_at);
  useEffect(() => {
    if (hasHistory) void read(firstVersion.current);
    return () => {
      ticket.current += 1;
    };
  }, [hasHistory, read]);

  const loadEarlier = async () => {
    if (!page?.older_cursor || isLoadingEarlier) return;
    const mine = ticket.current;
    setLoadingEarlier(true);
    try {
      const older = await api.sessionRead({
        agent,
        native_session_id,
        namespace,
        cursor: page.older_cursor,
        limit: READ_SIZE,
      });
      if (mine !== ticket.current) return;
      setPage(older);
      setMessages((current) => [...older.messages, ...current]);
    } catch (reason) {
      if (mine === ticket.current) {
        setError((reason as api.AppError).message);
      }
    } finally {
      setLoadingEarlier(false);
    }
  };

  return {
    page,
    messages,
    error,
    isReading,
    isLoadingEarlier,
    hasNewer: readVersion !== item.updated_at && item.updated_at !== null,
    reread: () => read(item.updated_at),
    loadEarlier,
  };
}

export type SessionHistory = ReturnType<typeof useHistory>;
