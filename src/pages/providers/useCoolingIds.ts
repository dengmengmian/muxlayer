import { useEffect, useState } from "react";
import * as api from "@/lib/api";
import { useClock } from "@/lib/useClock";
import { useLines } from "@/store/lines";
import type { ProviderRuntimeStatus } from "@/lib/bindings";

/// 现在被跳过的供应商。有请求结束时线路概况会更新，跟着重读；到点的自己消失。
export function useCoolingIds(): ReadonlySet<string> {
  const overview = useLines((s) => s.value);
  const now = useClock();
  const [runtimes, setRuntimes] = useState<ProviderRuntimeStatus[]>([]);
  useEffect(() => {
    let isCurrent = true;
    api
      .listProviderRuntimeStatus()
      .then((value) => isCurrent && setRuntimes(value))
      // 右侧详情会读同一份并报错，这里只是少一个标记。
      .catch(() => isCurrent && setRuntimes([]));
    return () => {
      isCurrent = false;
    };
  }, [overview]);
  return new Set(
    runtimes
      .filter(
        (item) =>
          item.cooldown_until !== null && Date.parse(item.cooldown_until) > now
      )
      .map((item) => item.provider_id)
  );
}
