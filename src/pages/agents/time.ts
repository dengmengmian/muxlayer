import type { MessageVars } from "@/lib/i18n";
import { durationMessage } from "@/lib/duration";

const MINUTE = 60_000;

/// 任务常常只跑几十秒，不到一分钟的按秒显示。
export function shortDuration(milliseconds: number): [string, MessageVars] {
  return milliseconds < MINUTE
    ? ["span.seconds", { n: Math.max(1, Math.round(milliseconds / 1000)) }]
    : durationMessage(milliseconds);
}
