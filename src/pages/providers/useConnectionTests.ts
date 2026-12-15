import { useCallback, useRef, useState } from "react";
import * as api from "@/lib/api";
import { useProviders } from "@/store/global";
import type { ProviderTestResult } from "@/lib/bindings";

export interface ConnectionTest {
  isRunning: boolean;
  result: ProviderTestResult | null;
  error: string | null;
}

/// 按供应商记住这次打开页面后的测试结果，切走再切回来还在。
export function useConnectionTests() {
  const [tests, setTests] = useState<Record<string, ConnectionTest>>({});
  const latest = useRef<Record<string, number>>({});

  const run = useCallback(async (id: string) => {
    const turn = (latest.current[id] ?? 0) + 1;
    latest.current[id] = turn;
    const put = (test: ConnectionTest) => {
      if (latest.current[id] === turn) {
        setTests((current) => ({ ...current, [id]: test }));
      }
    };
    put({ isRunning: true, result: null, error: null });
    try {
      const result = await api.testProvider(id);
      put({ isRunning: false, result, error: null });
    } catch (reason) {
      const { message } = reason as api.AppError;
      put({ isRunning: false, result: null, error: message });
    }
    await useProviders.getState().refetch();
  }, []);

  const clear = useCallback((id: string) => {
    latest.current[id] = (latest.current[id] ?? 0) + 1;
    setTests((current) =>
      Object.fromEntries(Object.entries(current).filter(([key]) => key !== id))
    );
  }, []);

  return { tests, run, clear };
}
