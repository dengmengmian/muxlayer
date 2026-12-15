import { useCallback, useEffect, useRef, useState } from "react";
import * as api from "@/lib/api";
import type { RequestPage, RequestQuery } from "@/lib/bindings";
import { mergeWhileReading } from "./model";

interface ListState {
  page: RequestPage | null;
  waiting: number;
  error: string | null;
  isLoading: boolean;
}

const EMPTY: ListState = {
  page: null,
  waiting: 0,
  error: null,
  isLoading: true,
};

/// `key` 变了（换筛选、翻页）就整页重读；`signal` 变了（有请求开始或结束）只做更新，
/// 而且在有人正在看的时候不插入新行。`query` 为 null 表示条件还没准备好。
export function useRequestList(
  key: string,
  query: (() => RequestQuery) | null,
  signal: unknown,
  isReading: () => boolean
) {
  const [state, setState] = useState<ListState>(EMPTY);
  const latest = useRef(0);
  const isReplacing = useRef(false);
  const inputs = useRef({ query, isReading });
  useEffect(() => {
    inputs.current = { query, isReading };
  });

  const reload = useCallback(async () => {
    const build = inputs.current.query;
    if (!build) return;
    const mine = ++latest.current;
    isReplacing.current = true;
    setState((old) => ({ ...old, isLoading: true }));
    try {
      const page = await api.listRequests(build());
      if (mine !== latest.current) return;
      setState({ page, waiting: 0, error: null, isLoading: false });
    } catch (reason) {
      if (mine !== latest.current) return;
      const error = (reason as api.AppError).message;
      setState((old) => ({ ...old, error, isLoading: false }));
    } finally {
      if (mine === latest.current) isReplacing.current = false;
    }
  }, []);

  const update = useCallback(async () => {
    const build = inputs.current.query;
    // 整页重读本来就会拿到最新的，不和它抢。
    if (!build || isReplacing.current) return;
    const mine = ++latest.current;
    try {
      const next = await api.listRequests(build());
      if (mine !== latest.current) return;
      setState((old) =>
        old.page && inputs.current.isReading()
          ? {
              ...mergedState(old.page, next),
              error: null,
              isLoading: false,
            }
          : { page: next, waiting: 0, error: null, isLoading: false }
      );
    } catch (reason) {
      if (mine !== latest.current) return;
      const error = (reason as api.AppError).message;
      setState((old) => ({ ...old, error, isLoading: false }));
    }
  }, []);

  const isReady = query !== null;
  useEffect(() => {
    if (isReady) void reload();
  }, [key, isReady, reload]);

  const seenSignal = useRef(signal);
  useEffect(() => {
    if (seenSignal.current === signal) return;
    seenSignal.current = signal;
    void update();
  }, [signal, update]);

  return { ...state, reload };
}

function mergedState(page: RequestPage, next: RequestPage) {
  const { shown, waiting } = mergeWhileReading(page, next);
  return { page: shown, waiting };
}
