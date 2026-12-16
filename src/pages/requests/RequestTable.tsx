import { Dot, TONE_TEXT } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cn, formatTimestamp } from "@/lib/utils";
import type { RequestSummary } from "@/lib/bindings";
import { OUTCOME_TONE, totalTokens } from "./model";

interface RequestTableProps {
  items: RequestSummary[];
  selectedId: string | null;
  onSelect: (id: string) => void;
}

export function RequestTable({
  items,
  selectedId,
  onSelect,
}: RequestTableProps) {
  const { t } = useI18n();
  return (
    <table
      aria-label={t("req.list")}
      className="w-full table-fixed text-left tabular-nums"
    >
      <thead className="sticky top-0 z-[1] bg-sheet text-xs text-text-secondary">
        <tr>
          <th className="h-[34px] w-[12%] pl-[26px] font-normal">
            {t("req.col.time")}
          </th>
          <th className="h-[34px] w-[16%] pr-3 font-normal">
            {t("lines.col.client_short")}
          </th>
          <th className="h-[34px] w-[13%] pr-3 font-normal">
            {t("req.col.provider")}
          </th>
          <th className="h-[34px] w-[23%] pr-3 font-normal">
            {t("req.col.model")}
          </th>
          <th className="h-[34px] w-[12%] pr-3 font-normal">
            {t("lines.col.status")}
          </th>
          <th className="h-[34px] w-[12%] pr-2 text-right font-normal">
            {t("req.col.latency")}
          </th>
          <th className="h-[34px] w-[12%] pr-[26px] text-right font-normal">
            {t("req.col.tokens")}
          </th>
        </tr>
      </thead>
      <tbody>
        {items.map((item) => (
          <RequestRow
            key={item.request_id}
            item={item}
            isSelected={item.request_id === selectedId}
            onSelect={() => onSelect(item.request_id)}
          />
        ))}
      </tbody>
    </table>
  );
}

function RequestRow({
  item,
  isSelected,
  onSelect,
}: {
  item: RequestSummary;
  isSelected: boolean;
  onSelect: () => void;
}) {
  const { t, locale } = useI18n();
  const tone = OUTCOME_TONE[item.outcome];
  const isFailed = item.outcome === "failed" && item.failure_kind;
  const fullTime = formatTimestamp(item.timestamp, locale);
  return (
    <tr
      aria-selected={isSelected}
      onClick={onSelect}
      className={cn(
        "h-[38px] border-b border-border align-middle text-[13px] leading-tight",
        isSelected
          ? "bg-selected [&>td]:text-accent"
          : "cursor-default hover:bg-hover"
      )}
    >
      <td className="whitespace-nowrap pl-[26px]">
        <button
          type="button"
          title={fullTime}
          aria-label={t("req.open", { time: fullTime })}
          className="font-mono text-xs"
          onClick={(event) => {
            event.stopPropagation();
            onSelect();
          }}
        >
          {clockText(item.timestamp, locale)}
        </button>
      </td>
      <td className="truncate pr-3">{item.client ?? "—"}</td>
      <td className="truncate pr-3" title={providerPath(item)}>
        {providerPath(item) ||
          (item.outcome === "blocked" ? t("req.not_sent") : "—")}
      </td>
      <td
        className="truncate pr-3 font-mono text-xs"
        title={item.model ?? undefined}
      >
        {item.model ?? "—"}
      </td>
      <td className="pr-3">
        <span className="flex items-baseline gap-1.5 whitespace-nowrap">
          <Dot tone={tone} />
          <span className={cn(TONE_TEXT[tone])}>{statusText(item, t)}</span>
          {isFailed && (
            <span className="text-xs text-text-muted">
              {t(`fail.${item.failure_kind}`)}
            </span>
          )}
          {item.outcome === "succeeded_after_switch" && (
            <span className="text-xs text-text-muted">
              {t("lines.switched_tag")}
            </span>
          )}
        </span>
      </td>
      <td className="whitespace-nowrap pr-2 text-right">{latencyText(item)}</td>
      <td className="whitespace-nowrap pr-[26px] text-right">
        {tokenCount(totalTokens(item))}
      </td>
    </tr>
  );
}

const providerPath = (item: RequestSummary) =>
  [...item.abandoned_providers, item.provider].filter(Boolean).join(" → ");

/// 表格按原型只放时刻，日期放在悬停提示和读屏标签里。
function clockText(iso: string, locale: string): string {
  return new Date(iso).toLocaleTimeString(locale === "zh" ? "zh-CN" : locale, {
    hour: "2-digit",
    minute: "2-digit",
    second: "2-digit",
    hour12: false,
  });
}

function latencyText(item: RequestSummary): string {
  if (item.latency_ms === null || item.latency_ms <= 0) return "—";
  return `${Math.round(item.latency_ms).toLocaleString("en-US")} ms`;
}

function tokenCount(value: number | null): string {
  return value === null ? "—" : value.toLocaleString("en-US");
}

function statusText(
  item: RequestSummary,
  t: ReturnType<typeof useI18n>["t"]
): string {
  if (item.status_code !== null) return String(item.status_code);
  return t(`req.outcome.${item.outcome}`);
}
