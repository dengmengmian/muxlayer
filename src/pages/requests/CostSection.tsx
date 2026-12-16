import { InspectorSection } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cacheHitRatePercent } from "@/lib/requestLogDebug";
import { formatCost, formatTimestamp } from "@/lib/utils";
import type { CostBasis, RequestTrace } from "@/lib/bindings";
import { readCostBasis, tokenText } from "./model";

/// 用量、花费，以及这笔钱是按什么价格算的。
export function CostSection({ trace }: { trace: RequestTrace }) {
  const { t } = useI18n();
  const { summary, attempts } = trace;
  const hasUsage =
    summary.input_tokens !== null || summary.output_tokens !== null;
  const hitRate = hasUsage
    ? cacheHitRatePercent(
        summary.cache_read_tokens ?? 0,
        summary.cache_write_tokens ?? 0,
        summary.input_tokens ?? 0
      )
    : null;
  const hasCacheReport = summary.cache_read_tokens !== null;
  const figures: [string, string][] = [
    ["req.tokens.input", tokenText(summary.input_tokens)],
    ["req.tokens.output", tokenText(summary.output_tokens)],
    ["req.tokens.cache_read", tokenText(summary.cache_read_tokens)],
    ["req.tokens.cache_write", tokenText(summary.cache_write_tokens)],
    [
      "req.tokens.hit",
      hasCacheReport && hitRate !== null ? `${Math.round(hitRate)}%` : "—",
    ],
    ["req.col.cost", formatCost(summary.cost)],
  ];
  const priced = attempts.flatMap((attempt) => {
    const basis = readCostBasis(attempt.cost_basis);
    return basis ? [{ attempt, basis }] : [];
  });
  return (
    <InspectorSection flush title={t("req.usage")}>
      <dl className="grid grid-cols-3 gap-x-3 gap-y-2 tabular-nums">
        {figures.map(([key, value]) => (
          <div key={key} className="flex flex-col-reverse">
            <dt className="text-xs text-text-muted">{t(key)}</dt>
            <dd className="font-semibold">{value}</dd>
          </div>
        ))}
      </dl>
      {!hasUsage && (
        <p className="text-xs text-text-muted">{t("req.usage_unknown")}</p>
      )}
      {hasUsage && summary.cost === null && (
        <p className="text-xs text-warning">{t("req.cost_unknown")}</p>
      )}
      {priced.map(({ attempt, basis }) => (
        <BasisText key={attempt.log_id} basis={basis} />
      ))}
      {summary.cost !== null && priced.length === 0 && (
        <p className="text-xs text-text-muted">{t("req.basis_missing")}</p>
      )}
    </InspectorSection>
  );
}

const PRICE_PARTS = [
  ["input_price", "req.tokens.input"],
  ["output_price", "req.tokens.output"],
  ["cache_read_price", "req.tokens.cache_read"],
  ["cache_write_price", "req.tokens.cache_write"],
] as const;

function BasisText({ basis }: { basis: CostBasis }) {
  const { t, locale } = useI18n();
  const isPerRequest = basis.unit === "usd_per_request";
  const prices = PRICE_PARTS.flatMap(([field, label]) => {
    const value = basis[field];
    return value === null ? [] : [`${t(label)} $${value}`];
  }).join(t("prov.list_join"));
  return (
    <div className="text-xs text-text-secondary [overflow-wrap:anywhere]">
      <p>
        {t(`req.basis.${basis.source}`, {
          provider: basis.price_provider,
          model: basis.model_pattern,
        })}
      </p>
      <p className="tabular-nums">
        {isPerRequest
          ? t("req.basis_per_request", { price: basis.request_price ?? "—" })
          : t("req.basis_per_million", { prices })}
      </p>
      {basis.effective_from && (
        <p className="tabular-nums text-text-muted">
          {t("req.basis_from", {
            time: formatTimestamp(basis.effective_from, locale),
          })}
        </p>
      )}
      {basis.retroactive && (
        <p className="text-warning">{t("req.basis_retroactive")}</p>
      )}
    </div>
  );
}
