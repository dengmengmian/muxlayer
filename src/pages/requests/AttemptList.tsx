import { InspectorSection, TONE_TEXT } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cn, formatCost, formatOptionalLatency } from "@/lib/utils";
import type { InternalCall, RequestAttempt } from "@/lib/bindings";
import { tokenText, totalTokens } from "./model";

/// 完整的尝试过程：先找了谁、为什么没成、最后谁答的。
export function AttemptList({
  attempts,
  onOpen,
}: {
  attempts: RequestAttempt[];
  onOpen: (logId: string) => void;
}) {
  const { t } = useI18n();
  const spans = attempts.map((a) => {
    const end = Date.parse(a.finished_at);
    return a.latency_ms !== null && a.latency_ms >= 0 && Number.isFinite(end)
      ? { start: end - a.latency_ms, end }
      : null;
  });
  const valid = spans.filter((span) => span !== null);
  const origin = Math.min(...valid.map((span) => span.start));
  const extent = Math.max(...valid.map((span) => span.end)) - origin;
  return (
    <InspectorSection flush title={t("req.attempts", { n: attempts.length })}>
      <ol className="flex flex-col">
        {attempts.map((attempt, position) => (
          <li
            key={attempt.log_id}
            className="border-t border-border py-2 first:border-t-0 first:pt-0"
          >
            <div className="flex items-baseline gap-2">
              <span className="w-4 flex-none tabular-nums text-text-muted">
                {position + 1}
              </span>
              <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">
                {attempt.provider ?? "—"}
              </span>
              {extent > 0 && spans[position] && (
                <span
                  className="h-1.5 w-[46%] rounded-full bg-hover"
                  aria-hidden
                >
                  <span
                    className={cn(
                      "block h-full rounded-full",
                      attempt.failure_kind ? "bg-error/60" : "bg-accent"
                    )}
                    style={{
                      marginLeft:
                        ((spans[position].start - origin) / extent) * 100 + "%",
                      width:
                        ((spans[position].end - spans[position].start) /
                          extent) *
                          100 +
                        "%",
                    }}
                  />
                </span>
              )}
              <span
                className={cn(
                  "flex-none",
                  TONE_TEXT[attempt.failure_kind ? "bad" : "live"]
                )}
              >
                {attempt.failure_kind
                  ? t(`fail.${attempt.failure_kind}`)
                  : t("req.attempt_ok")}
              </span>
            </div>
            <div className="pl-6 text-xs tabular-nums text-text-muted [overflow-wrap:anywhere]">
              {[
                attempt.model,
                attempt.status_code && `HTTP ${attempt.status_code}`,
                formatOptionalLatency(attempt.latency_ms),
              ]
                .filter(Boolean)
                .join(" · ")}
            </div>
            {attempt.error_message && (
              <p className="pl-6 text-xs text-text-secondary [overflow-wrap:anywhere]">
                {attempt.error_message}
              </p>
            )}
            <button
              type="button"
              className="link ml-6 text-xs"
              aria-label={t("req.content_of", { n: position + 1 })}
              onClick={() => onOpen(attempt.log_id)}
            >
              {t("req.content_open")}
            </button>
          </li>
        ))}
      </ol>
    </InspectorSection>
  );
}

/// MuxLayer 为这个请求自己发的调用（压缩历史），用户没发但会花钱。
export function InternalCalls({
  calls,
  onOpen,
}: {
  calls: InternalCall[];
  onOpen: (logId: string) => void;
}) {
  const { t } = useI18n();
  return (
    <InspectorSection flush title={t("req.internal", { n: calls.length })}>
      <p className="text-xs text-text-muted">{t("req.internal_note")}</p>
      <ul className="flex flex-col">
        {calls.map((call) => (
          <li
            key={call.log_id}
            className="border-t border-border py-2 [overflow-wrap:anywhere]"
          >
            {[call.provider, call.model].filter(Boolean).join(" · ") || "—"}
            <div className="text-xs tabular-nums text-text-muted">
              {[
                call.status_code && `HTTP ${call.status_code}`,
                formatOptionalLatency(call.latency_ms),
                t("req.tokens_n", { n: tokenText(totalTokens(call)) }),
                formatCost(call.cost),
              ]
                .filter(Boolean)
                .join(" · ")}
            </div>
            {call.error_message && (
              <p className="text-xs text-error">{call.error_message}</p>
            )}
            <button
              type="button"
              className="link text-xs"
              onClick={() => onOpen(call.log_id)}
            >
              {t("req.content_open")}
            </button>
          </li>
        ))}
      </ul>
    </InspectorSection>
  );
}
