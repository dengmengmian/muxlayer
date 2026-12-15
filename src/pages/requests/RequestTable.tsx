import { Dot, TONE_TEXT } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import {
  cn,
  formatCost,
  formatOptionalLatency,
  formatTimestamp,
} from "@/lib/utils";
import type { RequestSummary } from "@/lib/bindings";
import { OUTCOME_TONE, tokenText, totalTokens } from "./model";

const WIDE_ONLY = "hidden @min-[800px]/list:table-cell";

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
      <thead className="sticky top-0 z-[1] bg-bg text-xs text-text-muted">
        <tr>
          <th className="w-36 py-1.5 pl-6 font-normal">{t("req.col.time")}</th>
          <th className="w-28 py-1.5 font-normal">{t("req.col.outcome")}</th>
          <th className="py-1.5 font-normal">{t("req.col.provider")}</th>
          <th className={cn("w-32 py-1.5 font-normal", WIDE_ONLY)}>
            {t("req.col.client")}
          </th>
          <th className="w-16 py-1.5 text-right font-normal">
            {t("req.col.latency")}
          </th>
          <th className={cn("w-20 py-1.5 text-right font-normal", WIDE_ONLY)}>
            {t("req.col.tokens")}
          </th>
          <th className="w-24 py-1.5 pr-6 text-right font-normal">
            {t("req.col.cost")}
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
  return (
    <tr
      aria-selected={isSelected}
      onClick={onSelect}
      className={cn(
        "cursor-default border-t border-border align-top",
        isSelected ? "bg-selected" : "hover:bg-hover"
      )}
    >
      <td className="whitespace-nowrap py-2 pl-6">
        <button
          type="button"
          aria-label={t("req.open", {
            time: formatTimestamp(item.timestamp, locale),
          })}
          className="text-left"
          onClick={(event) => {
            event.stopPropagation();
            onSelect();
          }}
        >
          {formatTimestamp(item.timestamp, locale)}
        </button>
      </td>
      <td className="py-2 pr-2">
        <span className="flex items-baseline gap-2">
          <Dot tone={tone} />
          <span className={cn(TONE_TEXT[tone])}>
            {isFailed
              ? t(`fail.${item.failure_kind}`)
              : t(`req.outcome.${item.outcome}`)}
          </span>
        </span>
      </td>
      <td className="py-2 pr-3">
        <div className="truncate" title={providerPath(item)}>
          {providerPath(item) ||
            (item.outcome === "blocked" ? t("req.not_sent") : "—")}
        </div>
        <div
          className="truncate text-xs text-text-muted"
          title={item.model ?? undefined}
        >
          {item.model ?? "—"}
        </div>
      </td>
      <td className={cn("truncate py-2 pr-3", WIDE_ONLY)}>
        {item.client ?? "—"}
      </td>
      <td className="whitespace-nowrap py-2 text-right">
        {formatOptionalLatency(item.latency_ms)}
      </td>
      <td className={cn("py-2 text-right", WIDE_ONLY)}>
        {tokenText(totalTokens(item))}
      </td>
      <td className="whitespace-nowrap py-2 pr-6 text-right">
        {formatCost(item.cost)}
      </td>
    </tr>
  );
}

const providerPath = (item: RequestSummary) =>
  [...item.abandoned_providers, item.provider].filter(Boolean).join(" → ");
