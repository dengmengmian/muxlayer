import { useCallback, useEffect, useState } from "react";
import * as api from "@/lib/api";
import {
  Button,
  Dialog,
  Field,
  Notice,
  Segmented,
  useConfirm,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { formatTimestamp } from "@/lib/utils";
import type {
  CostBasis,
  PriceRecord,
  PriceUnit,
  ProviderView,
} from "@/lib/bindings";

const ANY_MODEL = "*";

interface Amounts {
  input: string;
  output: string;
  cacheRead: string;
  cacheWrite: string;
  request: string;
}

const EMPTY: Amounts = {
  input: "",
  output: "",
  cacheRead: "",
  cacheWrite: "",
  request: "",
};

const isAmount = (text: string) => /^\d+(\.\d+)?$/.test(text.trim());
const isBlankOrAmount = (text: string) => !text.trim() || isAmount(text);
const toText = (value: number | null) => (value === null ? "" : String(value));
const toNumber = (text: string) => (text.trim() ? Number(text) : null);

function amountsOf(record: PriceRecord | undefined): Amounts {
  if (!record) return EMPTY;
  return {
    input: toText(record.input_price),
    output: toText(record.output_price),
    cacheRead: toText(record.cache_read_price),
    cacheWrite: toText(record.cache_write_price),
    request: toText(record.request_price),
  };
}

/// 改一个模型（或这家全部模型）的价格。价格独立于表单，确定后立即生效。
export function PriceDialog({
  provider,
  model,
  current,
  onChanged,
  onClose,
}: {
  provider: ProviderView;
  model: string;
  current: CostBasis | null | undefined;
  onChanged: () => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [history, setHistory] = useState<PriceRecord[] | null>(null);
  const [pattern, setPattern] = useState(model);
  const [unit, setUnit] = useState<PriceUnit>("usd_per_1m_tokens");
  const [amounts, setAmounts] = useState<Amounts>(EMPTY);
  const [from, setFrom] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [isSaving, setSaving] = useState(false);
  const [ask, confirmDialog] = useConfirm();

  const activeOf = (list: PriceRecord[] | null, target: string) =>
    list?.find(
      (record) =>
        record.model_pattern === target && record.effective_until === null
    );
  const fill = (record: PriceRecord | undefined) => {
    setAmounts(amountsOf(record));
    if (record) setUnit(record.unit);
  };

  const load = useCallback(async () => {
    try {
      const all = await api.listPriceHistory(provider.id);
      setHistory(all);
      setError(null);
      return all;
    } catch (reason) {
      setError((reason as api.AppError).message);
      return null;
    }
  }, [provider.id]);
  useEffect(() => {
    let isCurrent = true;
    void load().then((all) => {
      if (isCurrent && all) fill(activeOf(all, model));
    });
    return () => {
      isCurrent = false;
    };
  }, [load, model]);

  const isPerRequest = unit === "usd_per_request";
  const isValid = isPerRequest
    ? isAmount(amounts.request)
    : isAmount(amounts.input) &&
      isAmount(amounts.output) &&
      isBlankOrAmount(amounts.cacheRead) &&
      isBlankOrAmount(amounts.cacheWrite);
  const active = activeOf(history, pattern);
  const related = (history ?? []).filter(
    (record) =>
      record.model_pattern === model || record.model_pattern === ANY_MODEL
  );

  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      await api.setModelPrice({
        provider_id: provider.id,
        model_pattern: pattern,
        unit,
        input_price: isPerRequest ? null : toNumber(amounts.input),
        output_price: isPerRequest ? null : toNumber(amounts.output),
        cache_read_price: isPerRequest ? null : toNumber(amounts.cacheRead),
        cache_write_price: isPerRequest ? null : toNumber(amounts.cacheWrite),
        request_price: isPerRequest ? toNumber(amounts.request) : null,
        effective_from: from ? new Date(from).toISOString() : null,
      });
      onChanged();
      onClose();
    } catch (reason) {
      setError((reason as api.AppError).message);
      setSaving(false);
    }
  };
  const stop = (record: PriceRecord) =>
    ask({
      title: t("prov.price_stop_title"),
      body: t("prov.price_stop_body"),
      confirmLabel: t("prov.price_stop"),
      run: async () => {
        await api.deleteModelPricing(record.id);
        onChanged();
        fill(undefined);
        await load();
      },
    });

  const amountField = (key: keyof Amounts, optional = false) => (
    <Field
      label={t(`prov.price.${key}`)}
      error={isBlankOrAmount(amounts[key]) ? null : t("prov.error.amount")}
    >
      {({ id, describedBy }) => (
        <input
          id={id}
          aria-describedby={describedBy}
          inputMode="decimal"
          className="form-input"
          placeholder={optional ? t("prov.price_auto") : "0.00"}
          value={amounts[key]}
          onChange={(event) =>
            setAmounts({ ...amounts, [key]: event.target.value })
          }
        />
      )}
    </Field>
  );

  return (
    <Dialog
      open
      title={t("prov.price_title", { name: model })}
      onClose={onClose}
      locked={isSaving}
      footer={
        <>
          {active && (
            <Button
              kind="danger"
              disabled={isSaving}
              className="mr-auto"
              onClick={() => stop(active)}
            >
              {t("prov.price_stop")}
            </Button>
          )}
          <Button onClick={onClose} disabled={isSaving}>
            {t("ui.cancel")}
          </Button>
          <Button
            kind="primary"
            busy={isSaving}
            disabled={!isValid || history === null}
            onClick={() => void save()}
          >
            {t("prov.price_save")}
          </Button>
        </>
      }
    >
      <p className="text-text-secondary">
        {current
          ? t(`prov.price_source.${current.source}`)
          : t("prov.price_source.none")}
        {t("prov.price_note")}
      </p>
      {error && <Notice tone="bad">{error}</Notice>}
      <div className="flex flex-wrap gap-3">
        <Segmented
          label={t("prov.price_scope")}
          value={pattern === ANY_MODEL ? "all" : "one"}
          options={[
            ["one", t("prov.price_scope_one")],
            ["all", t("prov.price_scope_all")],
          ]}
          onChange={(scope) => {
            const next = scope === "all" ? ANY_MODEL : model;
            setPattern(next);
            fill(activeOf(history, next));
          }}
        />
        <Segmented
          label={t("prov.price_unit")}
          value={unit}
          options={[
            ["usd_per_1m_tokens", t("prov.price_by_token")],
            ["usd_per_request", t("prov.price_by_request")],
          ]}
          onChange={setUnit}
        />
      </div>
      {isPerRequest ? (
        amountField("request")
      ) : (
        <>
          <p className="text-xs text-text-muted">{t("prov.price_unit_note")}</p>
          {amountField("input")}
          {amountField("output")}
          {amountField("cacheRead", true)}
          {amountField("cacheWrite", true)}
        </>
      )}
      <Field label={t("prov.price_from")} hint={t("prov.price_from_hint")}>
        {({ id, describedBy }) => (
          <input
            id={id}
            type="datetime-local"
            aria-describedby={describedBy}
            className="form-input"
            value={from}
            onChange={(event) => setFrom(event.target.value)}
          />
        )}
      </Field>
      {related.length > 0 && <PriceHistory records={related} />}
      {confirmDialog}
    </Dialog>
  );
}

function PriceHistory({ records }: { records: PriceRecord[] }) {
  const { t, locale } = useI18n();
  return (
    <section className="flex flex-col gap-1">
      <h3 className="font-semibold">{t("prov.price_history")}</h3>
      <ul className="text-xs tabular-nums">
        {records.map((record) => (
          <li
            key={record.id}
            className="flex flex-wrap gap-x-3 border-t border-border py-1"
          >
            <span className="flex-1">
              {formatTimestamp(record.effective_from, locale)} –{" "}
              {record.effective_until
                ? formatTimestamp(record.effective_until, locale)
                : t("prov.price_now")}
            </span>
            <span>
              {record.model_pattern === ANY_MODEL
                ? t("prov.price_scope_all")
                : t("prov.price_scope_one")}
            </span>
            <span>
              {record.unit === "usd_per_request"
                ? `$${record.request_price} ${t("prov.price_per_request")}`
                : `$${record.input_price} / $${record.output_price}`}
            </span>
          </li>
        ))}
      </ul>
    </section>
  );
}
