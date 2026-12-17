import { useEffect, useRef, type ReactNode } from "react";
import { ToolLogo } from "@/components/ui/ToolLogo";
import { useI18n } from "@/lib/i18n";
import { useClock } from "@/lib/useClock";
import { agoMessage } from "@/lib/relativeTime";
import { cn, formatTimestamp, formatOptionalLatency } from "@/lib/utils";
import type { RequestSummary } from "@/lib/bindings";
import { OUTCOME_TONE } from "./model";

interface RequestTableProps {
  items: RequestSummary[];
  selectedId?: string | null;
  detail?: ReactNode;
  onSelect: (id: string) => void;
}

export function RequestTable({
  items,
  selectedId,
  detail,
  onSelect,
}: RequestTableProps) {
  const { t, locale } = useI18n();
  const now = useClock(5000);
  const table = useRef<HTMLTableElement>(null);
  const recent = selectedId === undefined;
  useEffect(() => {
    const el = table.current?.querySelector<HTMLElement>(
      "button[aria-expanded=true]"
    );
    if (el) el.scrollIntoView?.({ block: "nearest" });
  }, [selectedId]);
  return (
    <table
      ref={table}
      aria-label={t("req.list")}
      className={cn("request-list", recent && "recent")}
    >
      <thead className={recent ? "" : "sr-only"}>
        <tr>
          <th>{t("lines.col.client_short")}</th>
          <th>{t("req.col.model")}</th>
          <th>{t("req.col.latency")}</th>
          <th>{t("req.col.time")}</th>
        </tr>
      </thead>
      {items.map((item) => {
        const expanded = item.request_id === selectedId;
        const tone = OUTCOME_TONE[item.outcome];
        const time = formatTimestamp(item.timestamp, locale);
        const seconds = Math.floor((now - Date.parse(item.timestamp)) / 1000);
        const provider =
          [...item.abandoned_providers, item.provider]
            .filter(Boolean)
            .join(" → ") ||
          (item.outcome === "blocked" ? t("req.not_sent") : "—");
        const status = t(`req.outcome.${item.outcome}`);
        const switched = item.outcome === "succeeded_after_switch";
        const failed = item.outcome === "failed";
        const latency = item.latency_ms;
        const click = () => onSelect(item.request_id);
        return (
          <tbody
            key={item.request_id}
            className={expanded ? "expanded" : undefined}
          >
            <tr
              className="request-row"
              aria-selected={expanded}
              onClick={click}
            >
              <td className="relative">
                {(tone === "bad" || tone === "warn") && (
                  <span
                    className={cn(
                      "absolute left-1 top-1/2 size-1.5 -translate-y-1/2 rounded-full",
                      tone === "bad" ? "bg-error" : "bg-warning"
                    )}
                    aria-hidden
                  />
                )}
                <button
                  type="button"
                  aria-expanded={recent ? undefined : expanded}
                  aria-label={t("req.open", { time })}
                  onClick={(e) => {
                    e.stopPropagation();
                    click();
                  }}
                  className="flex w-full items-center gap-2.5 text-left font-medium"
                >
                  {item.client && <ToolLogo name={item.client} size={16} />}
                  <span className="truncate" title={item.client ?? undefined}>
                    {item.client ?? "—"}
                  </span>
                </button>
              </td>
              <td>
                <div className="flex min-w-0 items-center gap-2">
                  <span className="truncate" title={item.model ?? undefined}>
                    {item.model ?? "—"}
                  </span>
                  <span
                    className="truncate text-xs text-text-muted"
                    title={provider}
                  >
                    {provider}
                  </span>
                  <span
                    title={status}
                    className={cn(
                      "shrink-0 text-xs",
                      tone === "bad"
                        ? "text-error"
                        : switched
                          ? "text-warning"
                          : "text-text-secondary",
                      item.outcome === "succeeded" && "sr-only"
                    )}
                  >
                    {failed && item.failure_kind
                      ? t(`fail.${item.failure_kind}`)
                      : item.outcome === "unknown"
                        ? "—"
                        : status}
                  </span>
                </div>
              </td>
              <td
                className={cn(
                  "font-mono text-xs",
                  latency !== null &&
                    latency > 10000 &&
                    (switched || item.outcome === "succeeded") &&
                    "text-warning"
                )}
              >
                {formatOptionalLatency(latency)}
              </td>
              <td className="text-xs text-text-muted">
                <time dateTime={item.timestamp} title={time}>
                  {seconds >= 1 && seconds < 60
                    ? t("req.seconds", { n: seconds })
                    : t(...agoMessage(item.timestamp, now))}
                </time>
              </td>
            </tr>
            {expanded && (
              <tr>
                <td colSpan={4}>{detail}</td>
              </tr>
            )}
          </tbody>
        );
      })}
    </table>
  );
}
