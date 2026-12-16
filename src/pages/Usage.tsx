import { useEffect, useState } from "react";
import { useNavigate, useSearchParams } from "react-router-dom";
import { SlidersHorizontal } from "lucide-react";
import * as api from "@/lib/api";
import {
  Button,
  LoadFailed,
  Loading,
  Notice,
  Segmented,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { formatCost } from "@/lib/utils";
import { useLines } from "@/store/lines";
import { useClients } from "@/store/clients";
import type { BudgetStatus, RequestStats } from "@/lib/bindings";
import { UsagePanel, USAGE_DAYS } from "./requests/UsagePanel";
import { clientIdOf, readFilters, type Filters } from "./requests/model";
import { PriceBudgetDialog } from "./usage/PriceBudgetDialog";

interface Summary {
  days: string;
  stats: RequestStats;
}

const budgetText = (limit: number | null): string =>
  limit === null
    ? ""
    : Number.isInteger(limit)
      ? `$${limit}`
      : formatCost(limit);

/// 用量与成本：时间范围、总量、趋势、明细和预算都在这一页。
export function UsagePage() {
  const { t, locale } = useI18n();
  const navigate = useNavigate();
  const [params, setParams] = useSearchParams();
  const signal = useLines((s) => s.value);
  const clients = useClients((s) => s.value);
  const refreshClients = useClients((s) => s.refresh);
  const [summary, setSummary] = useState<Summary | null>(null);
  const [budget, setBudget] = useState<BudgetStatus | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [version, setVersion] = useState(0);
  const [isBudgetOpen, setBudgetOpen] = useState(false);
  const days = params.get("days") ?? "1";

  useEffect(() => {
    void refreshClients();
  }, [refreshClients]);

  useEffect(() => {
    let isCurrent = true;
    const span = Number(days);
    Promise.all([api.getRequestStatsRange(span), api.getBudgetStatus()])
      .then(([stats, budgetNow]) => {
        if (!isCurrent) return;
        setSummary({ days, stats });
        setBudget(budgetNow);
        setError(null);
      })
      .catch((reason: api.AppError) => {
        if (isCurrent) setError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, [days, signal, version]);

  const viewParams = new URLSearchParams(params);
  if (!viewParams.get("by")) viewParams.set("by", "model");
  if (!viewParams.get("days")) viewParams.set("days", "1");
  const filters = readFilters(viewParams);
  const patchParams = (patch: Record<string, string>) =>
    setParams(
      (old) => {
        const next = new URLSearchParams(old);
        for (const [key, value] of Object.entries(patch)) {
          if (value) next.set(key, value);
          else next.delete(key);
        }
        return next;
      },
      { replace: true }
    );
  const showRequests = (patch: Partial<Filters>) => {
    const query = new URLSearchParams();
    for (const [key, value] of Object.entries(patch)) {
      if (!value) continue;
      query.set(
        key,
        key === "client" ? clientIdOf(value, clients) : String(value)
      );
    }
    navigate(`/requests?${query.toString()}`);
  };

  const stats = summary?.days === days ? summary.stats : null;
  const format = new Intl.NumberFormat(locale === "zh" ? "zh-CN" : "en-US");
  const tiles = stats
    ? [
        [t("usage.requests"), format.format(stats.total)],
        [
          t("usage.tokens"),
          format.format(stats.total_input_tokens + stats.total_output_tokens),
        ],
        [t("usage.cost"), formatCost(stats.total_cost)],
        [
          t("usage.budget"),
          budget?.limit != null ? budgetText(budget.limit) : t("usage.unset"),
        ],
      ]
    : [];

  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto flex w-full max-w-[1080px] flex-col px-[34px] pb-10 pt-6">
        <div className="flex flex-wrap items-center gap-2 pb-5">
          <Segmented
            label={t("req.filter.range")}
            value={days === "1" || days === "7" || days === "30" ? days : "1"}
            options={USAGE_DAYS.map((item) => [item, t(`req.days.${item}`)])}
            onChange={(next) => patchParams({ days: next })}
          />
          <div className="flex-1" />
          <Button onClick={() => setBudgetOpen(true)}>
            <SlidersHorizontal aria-hidden="true" className="h-4 w-4" />
            {t("usage.pricing")}
          </Button>
        </div>
        {error && !stats ? (
          <LoadFailed
            message={error}
            onRetry={() => setVersion((v) => v + 1)}
          />
        ) : !stats ? (
          <Loading className="px-0" />
        ) : (
          <div className="grid grid-cols-2 gap-6 border-y border-border py-5 @min-[720px]/main:grid-cols-4">
            {tiles.map(([label, value]) => (
              <div key={label} className="min-w-0">
                <div className="text-[13px] text-text-secondary">{label}</div>
                <div className="mt-1.5 truncate text-[26px] font-semibold tracking-[-0.03em] tabular-nums">
                  {value}
                </div>
              </div>
            ))}
          </div>
        )}
        {error && stats && (
          <Notice tone="warn">{t("req.stale", { error })}</Notice>
        )}
        <UsagePanel
          flush
          variant="page"
          budget={budget}
          params={viewParams}
          filters={filters}
          onParam={(patch) => patchParams(patch)}
          onShowRequests={showRequests}
        />
      </div>
      {isBudgetOpen && (
        <PriceBudgetDialog
          onClose={() => setBudgetOpen(false)}
          onSaved={() => setVersion((v) => v + 1)}
        />
      )}
    </div>
  );
}
