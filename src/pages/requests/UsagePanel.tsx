import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import * as api from "@/lib/api";
import { Cost, LoadFailed, Loading, Notice, Segmented } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cacheHitRatePercent } from "@/lib/requestLogDebug";
import { cn, formatCost, formatLatency } from "@/lib/utils";
import { useLines } from "@/store/lines";
import { useProviders, useRouteProfiles } from "@/store/global";
import type {
  BudgetStatus,
  CostBreakdown,
  DailyStat,
  RequestStats,
  RouteProfileStats,
} from "@/lib/bindings";
import { useLineText } from "../lines/useLineText";
import { SessionUsage } from "./SessionUsage";
import { tokenText, type Filters } from "./model";

export const DIMENSIONS = [
  "model",
  "client",
  "provider",
  "line",
  "session",
] as const;
type Dimension = (typeof DIMENSIONS)[number];
export const USAGE_DAYS = ["1", "7", "30"] as const;
type Days = (typeof USAGE_DAYS)[number];
const ROW_LIMIT = 100;

interface Usage {
  key: string;
  stats: RequestStats;
  rows: CostBreakdown[];
  lines: RouteProfileStats[];
}

interface UsagePanelProps {
  params: URLSearchParams;
  /// 嵌在别的页面里时不要再加左右留白。
  flush?: boolean;
  /// page：按原型排成趋势 + 明细；embedded：留在请求记录里的旧视图。
  variant?: "page" | "embedded";
  budget?: BudgetStatus | null;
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
  flush = false,
  variant = "embedded",
  budget = null,
  filters,
  onParam,
  onShowRequests,
}: UsagePanelProps) {
  const { t } = useI18n();
  const dimension = readChoice(params.get("by"), DIMENSIONS, "provider");
  const days = readChoice(params.get("days"), USAGE_DAYS, "7");
  const { usage, error, reload } = useUsage(dimension, days);
  const isPage = variant === "page";
  const dimensionControl = (
    <Segmented
      label={t("req.usage_by")}
      value={dimension}
      options={DIMENSIONS.map((item) => [item, t(`req.by.${item}`)])}
      onChange={(by) => onParam({ by })}
    />
  );
  const rangeControl = (
    <Segmented
      label={t("req.filter.range")}
      value={days}
      options={USAGE_DAYS.map((item) => [item, t(`req.days.${item}`)])}
      onChange={(next) => onParam({ days: next })}
    />
  );

  return (
    <div className={cn("flex flex-col gap-6", !flush && "px-6 pb-8")}>
      {!isPage && (
        <div className="flex flex-wrap items-center gap-2">
          {dimensionControl}
          {dimension !== "session" && rangeControl}
        </div>
      )}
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
          {isPage && <TrendSection daily={usage.stats.daily} />}
          <section className="flex flex-col gap-3">
            {isPage && (
              <div className="flex flex-wrap items-center gap-2">
                <h3 className="min-w-0 flex-1 text-[16px] font-semibold tracking-[-0.01em]">
                  {t("usage.detail")}
                </h3>
                {dimensionControl}
              </div>
            )}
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
          </section>
          {isPage ? (
            <BudgetNote budget={budget} />
          ) : (
            <>
              {days !== "1" && <DailyBars daily={usage.stats.daily} />}
              <Totals stats={usage.stats} />
            </>
          )}
        </>
      )}
    </div>
  );
}

function BudgetNote({ budget }: { budget: BudgetStatus | null }) {
  const { t } = useI18n();
  if (!budget) return null;
  const strategy = ["notify_only", "block", "force_cheapest"].includes(
    budget.strategy
  )
    ? budget.strategy
    : "notify_only";
  return (
    <p className="border-t border-border pt-3 text-xs text-text-secondary">
      {budget.limit === null
        ? t("usage.budget_none")
        : t("usage.budget_note", {
            amount: formatCost(budget.limit),
            strategy: t(`gwset.over.${strategy}`),
          })}
    </p>
  );
}

function TrendSection({ daily }: { daily: DailyStat[] }) {
  const { t } = useI18n();
  const busiest = peakOf(daily, (day) => day.total);
  return (
    <section className="flex flex-col gap-2">
      <div className="flex items-center gap-2">
        <h3 className="min-w-0 flex-1 text-[16px] font-semibold tracking-[-0.01em]">
          {t("req.daily")}
        </h3>
        <span className="text-xs text-text-secondary">
          {t("usage.daily_note")}
        </span>
      </div>
      {!busiest && (
        <p className="text-xs text-text-secondary">{t("usage.no_trend")}</p>
      )}
      {busiest && (
        <DailyFigure
          showTitle={false}
          title={t("req.daily")}
          label={t("req.daily_label", {
            day: busiest.date,
            n: busiest.total,
            failed: daily.reduce((sum, day) => sum + day.errors, 0),
          })}
          daily={daily}
          highest={busiest.total}
          valueOf={(day) => day.total}
          failedOf={(day) => day.errors}
        />
      )}
    </section>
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

const NUMBER_HEAD = "w-24 py-2 text-right font-normal";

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
  const navigate = useNavigate();
  const providers = useProviders((state) => state.items);
  if (rows.length === 0) {
    return <p className="text-text-secondary">{t("req.usage_none")}</p>;
  }
  const unpriced = rows.filter((row) => unpricedOf(row) > 0);
  const hasUnpriced = unpriced.length > 0;
  // 按模型、按工具汇总时不知道缺价的是哪一家，不指路。
  const names = new Set(
    dimension === "provider" ? unpriced.map((row) => row.key) : []
  );
  const toPrice = providers.filter((item) => names.has(item.name));
  return (
    <div>
      <table className="w-full table-fixed text-left tabular-nums">
        <thead className="text-xs text-text-secondary">
          <tr className="border-b border-border">
            <th className="py-2 font-normal">{t(`req.by.${dimension}`)}</th>
            <th className={NUMBER_HEAD}>{t("usage.calls")}</th>
            <th className="w-56 py-2 text-right font-normal">
              {t("usage.tokens_io")}
            </th>
            <th className="w-32 py-2 text-right font-normal">
              {t("usage.estimated_cost")}
            </th>
          </tr>
        </thead>
        <tbody>
          {rows.map((row) => (
            <tr key={row.key} className="border-b border-border align-middle">
              <td className="py-2.5 pr-3 [overflow-wrap:anywhere]">
                <button
                  type="button"
                  className="text-left font-medium hover:underline"
                  onClick={() => onPick(row.key)}
                >
                  {row.key}
                </button>
              </td>
              <td className="py-2.5 text-right">{row.request_count}</td>
              <td className="whitespace-nowrap py-2.5 text-right">
                {tokenText(row.input_tokens)} / {tokenText(row.output_tokens)}
              </td>
              <td className="py-2.5 text-right">
                <Cost
                  cost={row.cost}
                  calls={row.request_count}
                  unpriced={unpricedOf(row)}
                />
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      <p className="pt-2 text-xs text-text-muted">
        {t("req.calls_note")}
        {hasUnpriced && ` ${t("req.unpriced_note")}`}
      </p>
      {toPrice.length > 0 && (
        <p className="flex flex-wrap gap-x-3 pt-1 text-xs">
          {toPrice.map(({ id, name }) => (
            <button
              key={id}
              type="button"
              className="link"
              onClick={() =>
                navigate(`/providers?id=${encodeURIComponent(id)}`)
              }
            >
              {t("req.price_fix", { name })}
            </button>
          ))}
        </p>
      )}
    </div>
  );
}

const unpricedOf = (row: CostBreakdown) => row.unpriced_count ?? 0;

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
          <th className={NUMBER_HEAD}>{t("usage.requests")}</th>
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
            <td className="py-1.5 text-right">
              <Cost
                cost={row.cost}
                calls={row.request_count}
                unpriced={row.unpriced_count ?? 0}
              />
            </td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

/// 每天的请求走势；没花钱也要看得到请求和失败。
function DailyBars({ daily }: { daily: DailyStat[] }) {
  const { t } = useI18n();
  const busiest = peakOf(daily, (day) => day.total);
  if (!busiest) return null;
  return (
    <DailyFigure
      title={t("req.daily")}
      label={t("req.daily_label", {
        day: busiest.date,
        n: busiest.total,
        failed: daily.reduce((sum, day) => sum + day.errors, 0),
      })}
      daily={daily}
      highest={busiest.total}
      valueOf={(day) => day.total}
      failedOf={(day) => day.errors}
    />
  );
}

/// 数值最大的一天；全是 0 就没有。
const peakOf = (daily: DailyStat[], valueOf: (day: DailyStat) => number) =>
  daily.reduce<DailyStat | null>(
    (best, day) => (valueOf(day) > (best ? valueOf(best) : 0) ? day : best),
    null
  );

function DailyFigure({
  title,
  label,
  daily,
  highest,
  valueOf,
  failedOf = () => 0,
  showTitle = true,
}: {
  title: string;
  label: string;
  daily: DailyStat[];
  highest: number;
  valueOf: (day: DailyStat) => number;
  failedOf?: (day: DailyStat) => number;
  showTitle?: boolean;
}) {
  const { t } = useI18n();
  const W = 600;
  const H = 132;
  const TOP = 12;
  const BOTTOM = H - 12;
  const usable = BOTTOM - TOP;
  const xOf = (index: number) =>
    daily.length <= 1 ? W : (index / (daily.length - 1)) * W;
  const yOf = (value: number) => BOTTOM - (value / highest) * usable;
  const points = daily.map((day, index) => ({
    x: xOf(index),
    y: yOf(valueOf(day)),
    failed: failedOf(day),
    day,
  }));
  const line = points
    .map(
      (point, index) =>
        `${index === 0 ? "M" : "L"}${point.x.toFixed(1)} ${point.y.toFixed(1)}`
    )
    .join(" ");
  const area = `${line} L${W} ${BOTTOM} L0 ${BOTTOM} Z`;
  const last = points[points.length - 1];
  return (
    <figure className="flex flex-col gap-1">
      {showTitle && <figcaption className="font-semibold">{title}</figcaption>}
      <div role="img" aria-label={label} className="relative">
        <svg
          viewBox={`0 0 ${W} ${H}`}
          preserveAspectRatio="none"
          className="h-[150px] w-full text-accent"
        >
          {[0.25, 0.5, 0.75].map((ratio) => (
            <line
              key={ratio}
              x1="0"
              x2={W}
              y1={TOP + usable * ratio}
              y2={TOP + usable * ratio}
              stroke="var(--color-border)"
              strokeDasharray="3 4"
              strokeWidth="1"
            />
          ))}
          <path d={area} fill="currentColor" opacity="0.12" />
          <path
            d={line}
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            vectorEffect="non-scaling-stroke"
          />
          {points.map((point) => (
            <circle
              key={point.day.date}
              cx={point.x}
              cy={point.y}
              r="3"
              fill={point.failed > 0 ? "var(--color-error)" : "currentColor"}
            >
              <title>
                {t("req.daily_item", {
                  day: point.day.date,
                  n: point.day.total,
                  failed: point.day.errors,
                  cost: formatCost(point.day.cost),
                })}
              </title>
            </circle>
          ))}
          {last && <circle cx={last.x} cy={last.y} r="4" fill="currentColor" />}
        </svg>
      </div>
      <div className="flex justify-between text-xs tabular-nums text-text-secondary">
        <span>{daily[0]?.date.slice(5)}</span>
        <span>{daily[daily.length - 1]?.date.slice(5)}</span>
      </div>
      <p className="text-xs tabular-nums text-text-muted">{label}</p>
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
