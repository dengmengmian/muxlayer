import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import * as api from "@/lib/api";
import type {
  ScanReport,
  SessionAttention,
  SessionListItem,
  SessionListPage,
  SessionSort,
  SourceError,
} from "@/lib/bindings";
import { usePolling } from "@/lib/usePolling";
import { useSessionAttention } from "@/store/sessionAttention";
import { groupSessions, mergeFirstPage, sessionKey } from "./model";

export const PAGE_SIZE = 50;
const REFRESH_MS = 10_000;

export interface SessionFilters {
  agent: string;
  project: string;
  search: string;
}

interface ListState {
  items: SessionListItem[];
  nextCursor: string | null;
  attention: SessionAttention[];
  attentionTotal: number;
  sort: SessionSort;
  scan: ScanReport;
  sourceErrors: SourceError[];
}

function messageOf(reason: unknown): string {
  return (reason as api.AppError).message;
}

export function useSessionList({ agent, project, search }: SessionFilters) {
  const [list, setList] = useState<ListState | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [projects, setProjects] = useState<string[]>([]);
  const [found, setFound] = useState<ReadonlyMap<string, SessionListItem>>(
    new Map()
  );
  const [isScanning, setScanning] = useState(false);
  const [isLoadingMore, setLoadingMore] = useState(false);
  // 筛选一变就换代，旧条件的回应不再生效。
  const generation = useRef(0);
  const ticket = useRef(0);
  const moreInFlight = useRef(false);

  const query = useMemo(
    () => ({
      agent: agent || null,
      project: project || null,
      search: search || null,
      limit: PAGE_SIZE,
    }),
    [agent, project, search]
  );

  const accept = useCallback((page: SessionListPage, keepLoaded: boolean) => {
    useSessionAttention.getState().accept(page);
    setError(null);
    setList((current) => {
      const hasMorePages =
        keepLoaded && current !== null && current.items.length > PAGE_SIZE;
      return {
        items: hasMorePages
          ? mergeFirstPage(current.items, page.items, PAGE_SIZE)
          : page.items,
        nextCursor: hasMorePages ? current.nextCursor : page.next_cursor,
        attention: page.attention,
        attentionTotal: page.attention_total,
        sort: page.sort,
        scan: page.scan,
        sourceErrors: page.source_errors,
      };
    });
  }, []);

  const reload = useCallback(
    async (keepLoaded: boolean) => {
      const mine = generation.current;
      const order = ++ticket.current;
      const isStale = () =>
        mine !== generation.current || order !== ticket.current;
      try {
        const page = await api.sessionList(query);
        if (!isStale()) accept(page, keepLoaded);
      } catch (reason) {
        if (!isStale()) setError(messageOf(reason));
      }
    },
    [accept, query]
  );
  const latestReload = useRef(reload);
  useEffect(() => {
    latestReload.current = reload;
  }, [reload]);

  useEffect(() => {
    generation.current += 1;
    void reload(false);
  }, [reload]);

  /// 重新扫描本机历史，并看看哪些 CodeLeveler 在运行。
  const rescan = useCallback(async () => {
    setScanning(true);
    let failure: string | null = null;
    try {
      await api.sessionRefresh();
    } catch (reason) {
      failure = messageOf(reason);
    }
    const [, names] = await Promise.allSettled([
      api.sessionLevelerProbe(),
      api.sessionProjects(),
    ]);
    if (names.status === "fulfilled") setProjects(names.value);
    await latestReload.current(true);
    if (failure) setError(failure);
    setScanning(false);
  }, []);
  useEffect(() => void rescan(), [rescan]);

  const poll = useCallback(() => void reload(true), [reload]);
  usePolling(poll, REFRESH_MS);

  // 在对话里批准、回答或认领之后，侧栏的数字先变；列表跟着刷新，不等下一轮。
  const waitingTotal = useSessionAttention((s) => s.total);
  const listedTotal = list?.attentionTotal ?? null;
  useEffect(() => {
    if (listedTotal !== null && waitingTotal !== listedTotal) poll();
  }, [waitingTotal, listedTotal, poll]);

  const loadMore = async () => {
    if (!list?.nextCursor || moreInFlight.current) return;
    moreInFlight.current = true;
    setLoadingMore(true);
    const mine = generation.current;
    try {
      const page = await api.sessionList({ ...query, cursor: list.nextCursor });
      if (mine !== generation.current) return;
      setList((current) => {
        if (!current) return current;
        const known = new Set(current.items.map(sessionKey));
        const added = page.items.filter((item) => !known.has(sessionKey(item)));
        return {
          ...current,
          items: [...current.items, ...added],
          nextCursor: page.next_cursor,
        };
      });
    } catch (reason) {
      if (mine === generation.current) setError(messageOf(reason));
    } finally {
      moreInFlight.current = false;
      setLoadingMore(false);
    }
  };

  // 等用户处理的会话可能不在已加载的几页里，单独取回标题和项目。
  const missing = (list?.attention ?? []).filter(
    (entry) =>
      entry.native_session_id !== "" &&
      !list?.items.some((item) => sessionKey(item) === sessionKey(entry))
  );
  const missingKeys = missing.map(sessionKey).join("\n");
  const missingRef = useRef(missing);
  useEffect(() => {
    missingRef.current = missing;
  });
  useEffect(() => {
    if (!missingKeys) return;
    let isCurrent = true;
    void Promise.allSettled(
      missingRef.current.map((entry) =>
        api.sessionFind(entry.agent, entry.native_session_id, entry.namespace)
      )
    ).then((results) => {
      if (!isCurrent) return;
      const items = results.flatMap((result) =>
        result.status === "fulfilled" && result.value ? [result.value] : []
      );
      setFound(new Map(items.map((item) => [sessionKey(item), item])));
    });
    return () => {
      isCurrent = false;
    };
  }, [missingKeys]);

  const groups = useMemo(
    () => (list ? groupSessions(list.items, list.attention, found) : null),
    [list, found]
  );

  return {
    list,
    groups,
    error,
    projects,
    isScanning,
    isLoadingMore,
    reload: poll,
    rescan,
    loadMore,
  };
}

export type SessionListData = ReturnType<typeof useSessionList>;
