import { useI18n } from "@/lib/i18n";
import { formatCost } from "@/lib/utils";

/// 一组请求的花费。没价格就说没价格，绝不显示成 $0。
export function Cost({
  cost,
  calls,
  unpriced,
}: {
  cost: number;
  calls: number;
  unpriced: number;
}) {
  const { t } = useI18n();
  if (calls > 0 && unpriced >= calls) {
    return <span className="text-warning">{t("prov.price_none")}</span>;
  }
  return (
    <>
      {formatCost(cost)}
      {unpriced > 0 && (
        <span className="block text-xs text-warning">
          {t("req.unpriced", { n: unpriced })}
        </span>
      )}
    </>
  );
}
