import type { MessageVars } from "@/lib/i18n";

const MINUTE = 60_000;

/// 「2 小时 14 分」这样的时长；不足一分钟按 0 分钟算。
export function durationMessage(milliseconds: number): [string, MessageVars] {
  const minutes = Math.max(0, Math.floor(milliseconds / MINUTE));
  if (minutes < 60) return ["time.minutes", { m: minutes }];
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return ["time.hours", { h: hours, m: minutes % 60 }];
  return ["time.days", { d: Math.floor(hours / 24), h: hours % 24 }];
}
