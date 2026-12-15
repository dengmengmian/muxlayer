import { useEffect, useState } from "react";
import * as api from "@/lib/api";
import { LoadFailed, Loading, Notice, Segmented } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cacheHitRatePercent } from "@/lib/requestLogDebug";
import { cn, formatCost, formatLatency } from "@/lib/utils";
import { useLines } from "@/store/lines";
import { useRouteProfiles } from "@/store/global";
import type {
  CostBreakdown,
  DailyStat,
  RequestStats,
  RouteProfileStats,
} from "@/lib/bindings";
import { useLineText } from "../lines/useLineText";
import { SessionUsage } from "./SessionUsage";
import { tokenText, type Filters } from "./model";

export const DIMENSIONS = [
  "provider",
  "model",
  "client",
  "line",
  "session",
] as const;
type Dimension = (typeof DIMENSIONS)[number];
const DAYS = ["1", "7", "14", "30"] as const;
type Days = (typeof DAYS)[number];
const ROW_LIMIT = 100;
const BAR_PX = 48;

interface Usage {
  key: string;
  stats: RequestStats;
  rows: CostBreakdown[];
  lines: RouteProfileStats[];
}

interface UsagePanelProps {
  params: URLSearchParams;
  filters: Filters;
  onParam: (patch: Record<string, string>) => void;
  /// 带着一个条件跳到明细。
  onShowRequests: (patch: Partial<Filters>) => void;
}

const readChoice = <T extends string>(
  value: string | null,
  options: readonly T[],
  fallback: T
): T => options.find((option) => option === value) ?? fallback;

export function UsagePanel({
  params,
  filters,
  onParam,
  onShowRequests,
}: UsagePanelProps) {
  const { t } = useI18n();
  const dimension = readChoice(params.get("by"), DIMENSIONS, "provider");
  const days = readChoice(params.get("days"), DAYS, "7");
  const { usage, error, reload } = useUsage(dimension, days);

  return (
    <div className="flex flex-col gap-4 px-6 pb-8">
      <div className="flex flex-wrap items-center gap-2">
        <Segmented
          label={t("req.usage_by")}
          value={dimension}
          options={DIMENSIONS.map((item) => [item, t(`req.by.${item}`)])}
          onChange={(by) => onParam({ by })}
        />
        {dimension !== "session" && (
          <Segmented
            label={t("req.filter.range")}
            value={days}
            options={DAYS.map((item) => [item, t(`req.days.${item}`)])}
            onChange={(next) => onParam({ days: next })}
          />
        )}
      </div>
      {error && usage && (
        <Notice tone="warn">{t("req.stale", { error })}</Notice>
      )}
      {dimension === "session" ? (
        <SessionUsage filters={filters} onShowRequests={onShowRequests} />
      ) : !usage ? (
        error ? (
          <LoadFailed message={error} onRetry={reload} />
        ) : (
          <Loading className="px-0" />
        )
      ) : (
        <>
          {dimension === "line" ? (
            <LineTable
              rows={usage.lines}
              onPick={(line) => onShowRequests({ line })}
            />
          ) : (
            <CostTable
              dimension={dimension}
              rows={usage.rows}
              onPick={(value) => onShowRequests({ [dimension]: value })}
            />
          )}
          {days !== "1" && <DailyCost daily={usage.stats.daily} />}
          <Totals stats={usage.stats} />
        </>
      )}
    </div>
  );
}

function useUsage(dimension: Dimension, days: Days) {
  const signal = useLines((s) => s.value);
  const [usage, setUsage] = useState<Usage | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [version, setVersion] = useState(0);
  const key = `${dimension}:${days}`;

  useEffect(() => {
    if (dimension === "session") return;
    let isCurrent = true;
    const span = Number(days);
    const readers = {
      provider: api.aggregateCostByProvider,
      model: api.aggregateCostByModel,
      client: api.aggregateCostByClient,
    };
    Promise.all([
      api.getRequestStatsRange(span),
      dimension === "line" ? [] : readers[dimension](span, ROW_LIMIT),
      dimension === "line" ? api.aggregateRouteProfileStats(span) : [],
    ])
      .then(([stats, rows, lines]) => {
        if (!isCurrent) return;
        setUsage({ key, stats, rows, lines });
        setError(null);
      })
      .catch((reason: api.AppError) => {
        if (isCurrent) setError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, [dimension, days, key, signal, version]);

  return {
    // 换了维度或时间，旧表不能冒充新表。
    usage: usage?.key === key ? usage : null,
    error,
    reload: () => setVersion((value) => value + 1),
  };
}

const NUMBER_HEAD = "w-20 py-1.5 text-right font-normal";
const WIDE = "hidden @min-[760px]/main:table-cell";

function CostTable({
  dimension,
  rows,
  onPick,
}: {
  dimension: "provider" | "model" | "client";
  rows: CostBreakdown[];
  onPick: (value: string) => void;
}) {
  const { t } = useI18n();
  if (rows.length === 0) {
    return <p className="text-text-secondary">{t("req.usage_none")}</p>;
  }
  const hasUnpriced = rows.some((row) => unpricedOf(row) > 0);
  return (
    <div>
      <table className="w-full table-fixed text-left tabular-nums">
        <thead className="text-xs text-text-muted">
          <tr>
            <th className="py-1.5 font-normal">{t(`req.by.${dimension}`)}</th>
            <th className={NUMBER_HEAD}>{t("req.col.calls")}</th>
            <th className={NUMBER_HEAD}>{t("req.tokens.input")}</th>
            <th className={NUMBER_HEAD}>{t("req.tokens.output")}</th>
            <th className={cn(NUMBER_HEAD, WIDE)}>
              {t("req.tokens.cache_read")}
            </th>
            <th className={cn(NUMBER_HEAD, WIDE)}>
              {t("req.tokens.cache_write")}
            </th>
            <th className="w-32 py-1.5 text-right font-normal">
              {t("req.col.cost")}
            </th>
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr key={row.key} className="border-t border-border align-top">
              <td className="py-1.5 pr-3 [overflow-wrap:anywhere]">
                <button
                  type="button"
                  className="link text-left"
                  onClick={() => onPick(row.key)}
                >
                  {row.key}
                </button>
              </td>
              <td className="py-1.5 text-right">{row.request_count}</td>
              <td className="py-1.5 text-right">
                {tokenText(row.input_tokens)}
              </td>
              <td className="py-1.5 text-right">
                {tokenText(row.output_tokens)}
              </td>
              <td className={cn("py-1.5 text-right", WIDE)}>
                {tokenText(row.cache_read_tokens)}
              </td>
              <td className={cn("py-1.5 text-right", WIDE)}>
                {tokenText(row.cache_write_tokens)}
              </td>
              <td className="py-1.5 text-right">
                <CostCell row={row} />
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      <p className="pt-2 text-xs text-text-muted">
        {t("req.calls_note")}
        {hasUnpriced && ` ${t("req.unpriced_note")}`}
      </p>
    </div>
  );
}

const unpricedOf = (row: CostBreakdown) => row.unpriced_count ?? 0;

/// 没价格就说没价格，绝不显示成 $0。
function CostCell({ row }: { row: CostBreakdown }) {
  const { t } = useI18n();
  const unpriced = unpricedOf(row);
  if (unpriced >= row.request_count) {
    return <span className="text-warning">{t("prov.price_none")}</span>;
  }
  return (
    <>
      {formatCost(row.cost)}
      {unpriced > 0 && (
        <span className="block text-xs text-warning">
          {t("req.unpriced", { n: unpriced })}
        </span>
      )}
    </>
  );
}

function LineTable({
  rows,
  onPick,
}: {
  rows: RouteProfileStats[];
  onPick: (id: string) => void;
}) {
  const { t } = useI18n();
  const { lineName } = useLineText();
  const profiles = useRouteProfiles((s) => s.items);
  const used = rows.filter((row) => row.request_count > 0);
  if (used.length === 0) {
    return <p className="text-text-secondary">{t("req.usage_none")}</p>;
  }
  const nameOf = (id: string) => {
    const profile = profiles.find((item) => item.id === id);
    return profile
      ? `${lineName(profile.input_protocol)} · ${profile.name}`
      : t("req.line_deleted", { id });
  };
  return (
    <table className="w-full table-fixed text-left tabular-nums">
      <thead className="text-xs text-text-muted">
        <tr>
          <th className="py-1.5 font-normal">{t("req.by.line")}</th>
          <th className={NUMBER_HEAD}>{t("shell.requests")}</th>
          <th className={NUMBER_HEAD}>{t("req.col.success")}</th>
          <th className="w-24 py-1.5 text-right font-normal">
            {t("req.col.average")}
          </th>
          <th className="w-24 py-1.5 text-right font-normal">
            {t("req.col.cost")}
          </th>
        </tr>
      </thead>
      <tbody>
        {used.map((row) => (
          <tr
            key={row.route_profile_id}
            className="border-t border-border align-top"
          >
            <td className="py-1.5 pr-3 [overflow-wrap:anywhere]">
              <button
                type="button"
                className="link text-left"
                onClick={() => onPick(row.route_profile_id)}
              >
                {nameOf(row.route_profile_id)}
              </button>
            </td>
            <td className="py-1.5 text-right">{row.request_count}</td>
            <td className="py-1.5 text-right">
              {Math.round((row.success_count / row.request_count) * 100)}%
            </td>
            <td className="py-1.5 text-right">
              {formatLatency(Math.round(row.avg_latency_ms))}
            </td>
            <td className="py-1.5 text-right">{formatCost(row.cost)}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function DailyCost({ daily }: { daily: DailyStat[] }) {
  const { t } = useI18n();
  const highest = Math.max(...daily.map((day) => day.cost), 0);
  if (highest <= 0) return null;
  const peak = daily.find((day) => day.cost === highest);
  return (
    <figure className="flex flex-col gap-1">
      <figcaption className="font-semibold">{t("req.daily")}</figcaption>
      <div
        role="img"
        aria-label={t("req.daily_label", {
          day: peak?.date ?? "",
          cost: formatCost(highest),
        })}
        className="flex items-end gap-px"
        style={{ height: BAR_PX }}
      >
        {daily.map((day) => (
          <span
            key={day.date}
            title={t("req.daily_item", {
              day: day.date,
              n: day.total,
              failed: day.errors,
              cost: formatCost(day.cost),
            })}
            className="max-w-6 flex-1 bg-border-strong"
            style={{ height: Math.max(1, (day.cost / highest) * BAR_PX) }}
          />
        ))}
      </div>
      <p className="text-xs tabular-nums text-text-muted">
        {t("req.daily_label", {
          day: peak?.date ?? "",
          cost: formatCost(highest),
        })}
      </p>
    </figure>
  );
}

function Totals({ stats }: { stats: RequestStats }) {
  const { t } = useI18n();
  const hitRate = cacheHitRatePercent(
    stats.today_cache_read_tokens,
    stats.today_cache_write_tokens,
    stats.today_input_tokens
  );
  const today: [string, string][] = [
    ["shell.requests", String(stats.today_total)],
    ["req.outcome.failed", String(stats.today_errors)],
    ["req.tokens.input", tokenText(stats.today_input_tokens)],
    ["req.tokens.output", tokenText(stats.today_output_tokens)],
    ["req.tokens.cache_read", tokenText(stats.today_cache_read_tokens)],
    ["req.tokens.cache_write", tokenText(stats.today_cache_write_tokens)],
    ["req.tokens.hit", hitRate === null ? "—" : `${Math.round(hitRate)}%`],
    ["req.codex_compact", String(stats.today_codex_compact)],
    ["req.col.cost", formatCost(stats.today_cost)],
  ];
  const all: [string, string][] = [
    ["shell.requests", String(stats.total)],
    ["req.col.success", stats.total > 0 ? `${stats.success_rate}%` : "—"],
    [
      "req.col.average",
      stats.success > 0 ? formatLatency(stats.avg_latency_ms) : "—",
    ],
    [
      "req.col.tokens",
      tokenText(stats.total_input_tokens + stats.total_output_tokens),
    ],
    ["req.col.cost", formatCost(stats.total_cost)],
  ];
  return (
    <div className="flex flex-col gap-3 border-t border-border pt-4">
      <Figures title={t("req.today")} cells={today} />
      <Figures title={t("req.lifetime")} cells={all} />
      <p className="text-xs text-text-muted">{t("req.totals_note")}</p>
    </div>
  );
}

function Figures({
  title,
  cells,
}: {
  title: string;
  cells: [string, string][];
}) {
  const { t } = useI18n();
  return (
    <section>
      <h2 className="pb-1 font-semibold">{title}</h2>
      <dl className="flex flex-wrap gap-x-7 gap-y-2 tabular-nums">
        {cells.map(([key, value]) => (
          <div key={key} className="flex flex-col-reverse">
            <dt className="text-xs text-text-muted">{t(key)}</dt>
            <dd>{value}</dd>
          </div>
        ))}
      </dl>
    </section>
  );
}
