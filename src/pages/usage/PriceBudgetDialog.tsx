import { useEffect, useState } from "react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import { Button, Dialog, Loading, Notice, Segmented } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useGatewaySettings } from "@/store/global";
import { Pricing } from "@/pages/settings/Pricing";

const STRATEGIES = ["notify_only", "block", "force_cheapest"] as const;

const parseAmount = (raw: string): number | null => {
  const trimmed = raw.trim();
  if (trimmed === "") return 0;
  const value = Number(trimmed);
  return Number.isFinite(value) && value >= 0 ? value : null;
};

/// 价格与预算：每日提醒金额、预算上限、超预算策略，以及模型单价。
export function PriceBudgetDialog({
  onClose,
  onSaved,
}: {
  onClose: () => void;
  onSaved: () => void;
}) {
  const { t } = useI18n();
  const [settings, setSettings] = useState<api.GatewaySettings | null>(null);
  const [alertAt, setAlertAt] = useState("");
  const [limit, setLimit] = useState("");
  const [strategy, setStrategy] = useState<string>("notify_only");
  const [error, setError] = useState<string | null>(null);
  const [isSaving, setSaving] = useState(false);

  useEffect(() => {
    let isCurrent = true;
    api
      .getGatewaySettings()
      .then((value) => {
        if (!isCurrent) return;
        setSettings(value);
        setAlertAt(
          value.cost_alert_threshold != null
            ? String(value.cost_alert_threshold)
            : ""
        );
        setLimit(
          value.cost_budget_threshold != null
            ? String(value.cost_budget_threshold)
            : ""
        );
        setStrategy(value.cost_budget_strategy || "notify_only");
        setError(null);
      })
      .catch((reason: api.AppError) => {
        if (isCurrent) setError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, []);

  const save = async () => {
    const alertValue = parseAmount(alertAt);
    const limitValue = parseAmount(limit);
    if (alertValue === null || limitValue === null) {
      setError(t("usage.budget_invalid"));
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await api.updateGatewaySettings({
        cost_alert_enabled: alertValue > 0,
        cost_alert_threshold: alertValue > 0 ? alertValue : null,
        cost_budget_enabled: limitValue > 0,
        cost_budget_threshold: limitValue > 0 ? limitValue : null,
        cost_budget_strategy: strategy,
      });
      await useGatewaySettings.getState().refetch();
      toast("success", t("settings.saved"));
      onSaved();
      onClose();
    } catch (reason) {
      setError((reason as api.AppError).message);
      setSaving(false);
    }
  };

  return (
    <Dialog
      open
      wide
      title={t("usage.pricing")}
      onClose={onClose}
      locked={isSaving}
      footer={
        <>
          <Button onClick={onClose} disabled={isSaving}>
            {t("ui.cancel")}
          </Button>
          <Button
            kind="primary"
            busy={isSaving}
            disabled={!settings}
            onClick={() => void save()}
          >
            {t("usage.save_rules")}
          </Button>
        </>
      }
    >
      {!settings && !error && <Loading className="px-0" />}
      {!settings && error && <Notice tone="bad">{error}</Notice>}
      {settings && (
        <>
          <h3 className="text-[15px] font-semibold">{t("usage.budget")}</h3>
          <div className="grid grid-cols-1 gap-4 min-[600px]:grid-cols-2">
            <label className="flex min-w-0 flex-col gap-1.5 text-text-secondary">
              {t("usage.alert_threshold")}
              <input
                className="form-input"
                type="number"
                min="0"
                step="0.01"
                inputMode="decimal"
                value={alertAt}
                onChange={(event) => setAlertAt(event.target.value)}
              />
            </label>
            <label className="flex min-w-0 flex-col gap-1.5 text-text-secondary">
              {t("usage.daily_limit")}
              <input
                className="form-input"
                type="number"
                min="0"
                step="0.01"
                inputMode="decimal"
                value={limit}
                onChange={(event) => setLimit(event.target.value)}
              />
            </label>
          </div>
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-text-secondary">
              {t("usage.over_budget")}
            </span>
            <Segmented
              label={t("usage.over_budget")}
              value={
                STRATEGIES.find((item) => item === strategy) ?? STRATEGIES[0]
              }
              options={STRATEGIES.map((item) => [
                item,
                t(`gwset.over.${item}`),
              ])}
              onChange={setStrategy}
            />
          </div>
          {error && <Notice tone="bad">{error}</Notice>}
          <Pricing />
        </>
      )}
    </Dialog>
  );
}
