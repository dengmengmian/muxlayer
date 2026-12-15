import type { MessageVars } from "@/lib/i18n";

const SECOND = 1000;
const MINUTE = 60 * SECOND;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

/// 「3 分钟前」。时间在未来（时钟有偏差）时按「刚刚」算。
export function agoMessage(iso: string, now: number): [string, MessageVars] {
  const elapsed = now - Date.parse(iso);
  if (elapsed < MINUTE) return ["ago.now", {}];
  if (elapsed < HOUR) {
    return ["ago.minutes", { n: Math.floor(elapsed / MINUTE) }];
  }
  if (elapsed < DAY) return ["ago.hours", { n: Math.floor(elapsed / HOUR) }];
  return ["ago.days", { n: Math.floor(elapsed / DAY) }];
}

/// 距离某个时刻还有多久；已过返回 null。
export function untilMessage(
  iso: string,
  now: number
): [string, MessageVars] | null {
  const left = Date.parse(iso) - now;
  if (!(left > 0)) return null;
  return left < MINUTE
    ? ["span.seconds", { n: Math.ceil(left / SECOND) }]
    : ["span.minutes", { n: Math.ceil(left / MINUTE) }];
}
