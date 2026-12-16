import { useMemo } from "react";
import { useNavigate } from "react-router-dom";
import { useI18n } from "@/lib/i18n";
import type { RequestPage, BudgetStatus, RequestSummary } from "@/lib/bindings";
import { formatCost } from "@/lib/utils";

export function median(items: RequestSummary[]) {
  const times = items
    .flatMap((row) =>
      row.latency_ms !== null && row.latency_ms > 0 ? [row.latency_ms] : []
    )
    .sort((a, b) => a - b);
  const mid = Math.floor(times.length / 2);
  if (!times.length) return null;
  const ms = times.length % 2 ? times[mid] : (times[mid - 1] + times[mid]) / 2;
  return ms >= 1000 ? (ms / 1000).toFixed(1) + "s" : Math.round(ms) + " ms";
}

export function Today({
  today,
  budget,
  now,
  switches,
  failures,
}: {
  today: RequestPage | null;
  budget: BudgetStatus | null;
  now: number;
  switches: number | null;
  failures: number | null;
}) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const complete =
    today && today.items.length === today.total ? today.items : null;
  const latency = useMemo(() => complete && median(complete), [complete]);
  const count = complete
    ? complete.filter((row) => row.outcome === "succeeded_after_switch").length
    : switches;
  const failed =
    complete?.filter((row) => row.outcome === "failed").length ?? failures;
  const view = (outcome = "") =>
    navigate(
      "/requests?range=today&source=gateway" +
        (outcome ? "&outcome=" + outcome : "")
    );
  if (!today && !budget) return null;
  return (
    <section className="today" aria-label={t("lines.forwarded")}>
      <div>
        {today && (
          <button
            className="block text-left text-text-secondary"
            onClick={() => view()}
          >
            {t("lines.forwarded")}
            <strong className="mt-2 block text-[48px] font-semibold leading-[48px] tracking-[-.05em] text-text-primary">
              {today.total.toLocaleString("en-US")}
            </strong>
          </button>
        )}
        <div className="metrics">
          {latency && (
            <div>
              {t("lines.median")}
              <b>{latency}</b>
            </div>
          )}
          {budget && (
            <button className="text-left" onClick={() => navigate("/usage")}>
              <span className="sr-only">
                {t("lines.today_cost", {
                  cost: formatCost(budget.spent_today),
                })}
              </span>
              <span aria-hidden>{t("req.col.cost")}</span>
              <b>
                <span aria-hidden>{formatCost(budget.spent_today)}</span>
                {budget.limit !== null && budget.limit > 0 && (
                  <span className="text-xs font-normal text-text-muted">
                    {" "}
                    / {formatCost(budget.limit)}
                  </span>
                )}
              </b>
              {budget.limit !== null && budget.limit > 0 && (
                <span className="mt-1 block h-0.5 bg-border">
                  <span
                    className="block h-full bg-accent"
                    style={{
                      width:
                        Math.min(
                          100,
                          (budget.spent_today / budget.limit) * 100
                        ) + "%",
                    }}
                  />
                </span>
              )}
            </button>
          )}
          {count !== null && (
            <button
              className="text-left"
              onClick={() => view("succeeded_after_switch")}
            >
              <span>{t("lines.switch_count")}</span>
              <b>{count}</b>
            </button>
          )}
        </div>
      </div>
      {complete && <Hourly items={complete} hour={new Date(now).getHours()} />}
      <div className="col-span-full flex flex-wrap gap-3 text-xs empty:hidden">
        {!!failed && (
          <button className="text-error" onClick={() => view("failed")}>
            {t("lines.today_failed", { n: failed })}
          </button>
        )}
        {budget && budget.unpriced_today > 0 && (
          <button className="text-warning" onClick={() => navigate("/usage")}>
            {t("req.unpriced_today", { n: budget.unpriced_today })}
          </button>
        )}
      </div>
    </section>
  );
}

function Hourly({ items, hour }: { items: RequestSummary[]; hour: number }) {
  const { t } = useI18n();
  const { names, bars, peak } = useMemo(() => {
    const names = Array.from(
      new Set(items.map((row) => row.client ?? "—"))
    ).sort();
    const bars = Array.from({ length: 24 }, () => ({
      total: 0,
      counts: new Map<string, number>(),
    }));
    for (const row of items) {
      const bar = bars[new Date(row.timestamp).getHours()];
      if (!bar) continue;
      const name = row.client ?? "—";
      bar.total++;
      bar.counts.set(name, (bar.counts.get(name) ?? 0) + 1);
    }
    return { names, bars, peak: Math.max(1, ...bars.map((b) => b.total)) };
  }, [items]);
  const color = (i: number) =>
    ["var(--color-chart-1)", "var(--color-chart-2)", "var(--color-chart-3)"][
      i % 3
    ];
  return (
    <figure className="min-w-0">
      <figcaption className="mb-3 flex min-h-5 flex-wrap gap-x-4 text-xs text-text-secondary">
        {names.length === 0 && t("lines.chart")}
        {names.map((name, i) => (
          <span key={name} className="flex items-center gap-1.5">
            <i
              className="size-2 rounded-[2px]"
              style={{ background: color(i) }}
            />
            {name}
          </span>
        ))}
      </figcaption>
      <div className="flex h-[84px] items-end gap-[5px]">
        {bars.map((bar, i) => {
          const title =
            String(i).padStart(2, "0") +
            ":00 · " +
            bar.total +
            " " +
            Array.from(bar.counts, ([name, n]) => name + " " + n).join(" · ");
          return (
            <div
              key={i}
              className="flex flex-1 flex-col-reverse overflow-hidden rounded-t-[3px] bg-border-strong"
              aria-label={title}
              title={title}
              style={{
                height: i > hour ? 0 : Math.max(2, (bar.total / peak) * 84),
              }}
            >
              {names.map(
                (name, k) =>
                  bar.counts.has(name) && (
                    <i
                      key={name}
                      style={{
                        background: color(k),
                        flex: bar.counts.get(name),
                      }}
                    />
                  )
              )}
            </div>
          );
        })}
      </div>
      <div className="mt-2 flex justify-between border-t border-border pt-2 font-mono text-xs text-text-muted">
        {["00", "06", "12", "18", "24"].map((h) => (
          <span key={h}>{h}:00</span>
        ))}
      </div>
    </figure>
  );
}
