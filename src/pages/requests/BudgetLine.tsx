import { useEffect, useState } from "react";
import { Link } from "react-router-dom";
import * as api from "@/lib/api";
import { useI18n } from "@/lib/i18n";
import { cn, formatCost } from "@/lib/utils";
import { useLines } from "@/store/lines";
import type { BudgetStatus } from "@/lib/bindings";

/// 今天花了多少、还剩多少。口径和预算闸一致：只算经网关花掉的钱。
export function BudgetLine() {
  const { t } = useI18n();
  const signal = useLines((s) => s.value);
  const [budget, setBudget] = useState<BudgetStatus | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let isCurrent = true;
    api
      .getBudgetStatus()
      .then((value) => {
        if (!isCurrent) return;
        setBudget(value);
        setError(null);
      })
      .catch((reason: api.AppError) => {
        if (isCurrent) setError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, [signal]);

  return (
    <span className="flex flex-wrap gap-x-2">
      {error ? (
        <span className="text-error">{t("req.budget_failed", { error })}</span>
      ) : budget ? (
        <BudgetText budget={budget} />
      ) : (
        <span>{t("ui.loading")}</span>
      )}
      <Link className="link" to="/settings/gateway">
        {t(
          budget && budget.limit === null ? "req.budget_set" : "req.budget_open"
        )}
      </Link>
    </span>
  );
}

function BudgetText({ budget }: { budget: BudgetStatus }) {
  const { t } = useI18n();
  const spent = t("req.spent_today", { cost: formatCost(budget.spent_today) });
  const unpriced = budget.unpriced_today > 0 && (
    <span className="text-warning">
      {t("req.unpriced_today", { n: budget.unpriced_today })}
    </span>
  );
  if (budget.limit === null) {
    return (
      <>
        <span>{spent}</span>
        {unpriced}
      </>
    );
  }
  const left = budget.limit - budget.spent_today;
  const isOver = left < 0;
  return (
    <>
      {/* 花了多少放悬停提示，工具条留出宽度给筛选。 */}
      <span title={spent} className={cn(isOver && "text-warning")}>
        {isOver
          ? t(`req.budget_over.${budget.strategy}`, {
              limit: formatCost(budget.limit),
            })
          : t("req.budget_left", {
              left: formatCost(left),
              limit: formatCost(budget.limit),
            })}
      </span>
      {unpriced}
    </>
  );
}
