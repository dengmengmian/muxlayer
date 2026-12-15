import { useEffect, useState } from "react";

/// 「3 分钟前」「还剩 40 秒」这类文字要自己往前走，不能等下次刷新。
export function useClock(everyMs = 10_000): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), everyMs);
    return () => clearInterval(timer);
  }, [everyMs]);
  return now;
}
