import { useEffect, useState } from "react";
import { Pencil, Trash2 } from "lucide-react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import { useCloseGuard } from "@/components/common/useCloseGuard";
import {
  Button,
  Dialog,
  Field,
  IconButton,
  LoadFailed,
  SettingRow,
  Tag,
  useConfirm,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { usePricing } from "@/store/global";
import type { ModelPricing } from "@/lib/bindings";
import { SettingGroup } from "./parts";

export function Pricing() {
  const { t } = useI18n();
  const { items, error, loading, refetch } = usePricing();
  const [isOpen, setOpen] = useState(false);
  const [hasRead, setRead] = useState(false);
  useEffect(() => {
    void refetch().then(() => setRead(true));
  }, [refetch]);
  const custom = items.filter(({ is_custom }) => is_custom).length;
  return (
    <SettingGroup title={t("price.title")} hint={t("price.hint")}>
      {error ? (
        <LoadFailed
          title={t("price.failed")}
          message={error}
          busy={loading}
          onRetry={() => void refetch()}
        />
      ) : (
        <SettingRow
          title={
            hasRead
              ? t("price.count", { n: items.length, custom })
              : t("ui.loading")
          }
        >
          <Button disabled={!hasRead} onClick={() => setOpen(true)}>
            {t("price.manage")}
          </Button>
        </SettingRow>
      )}
      {isOpen && <PriceTable items={items} onClose={() => setOpen(false)} />}
    </SettingGroup>
  );
}

function PriceTable({
  items,
  onClose,
}: {
  items: ModelPricing[];
  onClose: () => void;
}) {
  const { t } = useI18n();
  const refetch = usePricing((s) => s.refetch);
  const [query, setQuery] = useState("");
  const [editing, setEditing] = useState<ModelPricing | "new" | null>(null);
  const [ask, dialog] = useConfirm();
  const needle = query.trim().toLowerCase();
  const visible = items.filter(({ provider, model_pattern }) =>
    `${provider} ${model_pattern}`.toLowerCase().includes(needle)
  );
  const askRemove = (item: ModelPricing) =>
    ask({
      title: t("price.remove_title", { model: item.model_pattern }),
      body: t("price.remove_body"),
      confirmLabel: t("price.delete"),
      danger: true,
      run: async () => {
        await api.deleteModelPricing(item.id);
        // 删掉后可能露出同名的内置价格，重新读而不是只去掉这一行。
        await refetch();
        toast("success", t("price.deleted"));
      },
    });
  return (
    <Dialog
      open
      wide
      title={t("price.title")}
      onClose={onClose}
      footer={
        <>
          <Button className="mr-auto" onClick={() => setEditing("new")}>
            {t("price.add")}
          </Button>
          <Button onClick={onClose}>{t("ui.close")}</Button>
        </>
      }
    >
      <input
        aria-label={t("price.search")}
        placeholder={t("price.search")}
        className="form-input w-full"
        value={query}
        onChange={(event) => setQuery(event.target.value)}
        data-autofocus
      />
      <div className="h-[44vh] overflow-y-auto">
        {visible.length === 0 ? (
          <p className="py-4 text-text-secondary">
            {t(items.length === 0 ? "price.empty" : "price.none")}
          </p>
        ) : (
          <table className="w-full table-fixed">
            <thead className="sticky top-0 bg-card text-xs text-text-secondary">
              <tr>
                {(["provider", "model"] as const).map((key) => (
                  <th key={key} className="py-1 text-left font-normal">
                    {t(`price.${key}`)}
                  </th>
                ))}
                {(["input", "output"] as const).map((key) => (
                  <th key={key} className="w-20 py-1 text-right font-normal">
                    {t(`price.${key}`)}
                  </th>
                ))}
                <th className="w-20" />
              </tr>
            </thead>
            <tbody>
              {visible.map((item) => (
                <tr key={item.id} className="border-t border-border">
                  <td className="truncate py-1 pr-2" title={item.provider}>
                    {item.provider}
                  </td>
                  <td className="py-1 pr-2">
                    <span className="flex items-center gap-1.5">
                      <code
                        className="truncate text-xs"
                        title={item.model_pattern}
                      >
                        {item.model_pattern}
                      </code>
                      {item.is_custom && <Tag>{t("price.custom")}</Tag>}
                    </span>
                  </td>
                  <td className="text-right tabular-nums">
                    ${item.input_price}
                  </td>
                  <td className="text-right tabular-nums">
                    ${item.output_price}
                  </td>
                  <td className="whitespace-nowrap text-right">
                    <IconButton
                      label={t("price.edit", { model: item.model_pattern })}
                      icon={Pencil}
                      onClick={() => setEditing(item)}
                    />
                    {item.is_custom && (
                      <IconButton
                        label={t("price.remove", { model: item.model_pattern })}
                        icon={Trash2}
                        onClick={() => askRemove(item)}
                      />
                    )}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </div>
      {editing && (
        <PriceForm
          item={editing === "new" ? null : editing}
          onClose={() => setEditing(null)}
        />
      )}
      {dialog}
    </Dialog>
  );
}

const parsePrice = (text: string): number | null => {
  const value = text.trim() === "" ? NaN : Number(text);
  return Number.isFinite(value) && value >= 0 ? value : null;
};

function PriceForm({
  item,
  onClose,
}: {
  item: ModelPricing | null;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const refetch = usePricing((s) => s.refetch);
  const [original] = useState({
    provider: item?.provider ?? "",
    model: item?.model_pattern ?? "",
    input: item ? String(item.input_price) : "",
    output: item ? String(item.output_price) : "",
  });
  const [form, setForm] = useState(original);
  const isDirty = JSON.stringify(form) !== JSON.stringify(original);
  const [close, guard] = useCloseGuard(isDirty, onClose);
  const [isChecked, setChecked] = useState(false);
  const [isSaving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const input = parsePrice(form.input);
  const output = parsePrice(form.output);
  const required = (value: string) =>
    isChecked && !value.trim() ? t("price.required") : null;

  const save = async () => {
    setChecked(true);
    const provider = form.provider.trim();
    const model = form.model.trim();
    if (!provider || !model || input === null || output === null) return;
    setSaving(true);
    setError(null);
    try {
      await api.upsertModelPricing(provider, model, input, output);
      await refetch();
      toast("success", t("price.saved"));
      onClose();
    } catch (reason) {
      setError((reason as api.AppError).message);
      setSaving(false);
    }
  };
  const field = (
    key: keyof typeof form,
    problem: string | null,
    options: { hint?: string; isFixed?: boolean; prefix?: string } = {}
  ) => (
    <Field label={t(`price.${key}`)} hint={options.hint} error={problem}>
      {({ id, describedBy }) => (
        <>
          {options.prefix && <span>{options.prefix}</span>}
          <input
            id={id}
            aria-describedby={describedBy}
            aria-invalid={problem ? true : undefined}
            className="form-input min-w-0 flex-1"
            value={form[key]}
            disabled={isSaving || options.isFixed}
            onChange={(event) =>
              setForm({ ...form, [key]: event.target.value })
            }
          />
        </>
      )}
    </Field>
  );
  const isFixed = item !== null;
  const priceProblem = (value: number | null) =>
    isChecked && value === null ? t("price.number") : null;
  return (
    <Dialog
      open
      title={t(item ? "price.form_edit" : "price.form_add")}
      onClose={close}
      locked={isSaving}
      footer={
        <>
          <Button onClick={close} disabled={isSaving}>
            {t("ui.cancel")}
          </Button>
          <Button kind="primary" busy={isSaving} onClick={() => void save()}>
            {t("settings.save")}
          </Button>
        </>
      }
    >
      {field("provider", required(form.provider), { isFixed })}
      {field("model", required(form.model), {
        isFixed,
        hint: isFixed ? undefined : t("price.model_hint"),
      })}
      {field("input", priceProblem(input), { prefix: "$" })}
      {field("output", priceProblem(output), { prefix: "$" })}
      {error && (
        <p role="alert" className="text-error">
          {error}
        </p>
      )}
      {guard}
    </Dialog>
  );
}
