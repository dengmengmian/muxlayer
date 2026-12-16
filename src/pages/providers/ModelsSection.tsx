import { useCallback, useEffect, useState } from "react";
import { Pencil, Plus, RefreshCw, Trash2 } from "lucide-react";
import * as api from "@/lib/api";
import { Button, Field, IconButton, Tag } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type { CostBasis, ProviderView } from "@/lib/bindings";
import { AddModelDialog } from "./AddModelDialog";
import { ProviderSection } from "./DetailSection";
import { ModelDialog } from "./ModelDialog";
import { PriceDialog } from "./PriceDialog";
import { ReadModelsDialog } from "./ReadModelsDialog";
import {
  catalogContextWindow,
  listedModels,
  priceText,
  removeModel,
} from "./model";
import type { ProviderDraftState } from "./useProviderDraft";

type Opened =
  | { kind: "read" }
  | { kind: "add" }
  | { kind: "edit"; model: string }
  | { kind: "price"; model: string };

/// undefined = 还没读到，null = 没有可用价格。
type Prices = Record<string, CostBasis | null>;

function useEffectivePrices(providerId: string, models: string[]) {
  const [prices, setPrices] = useState<Prices>({});
  const [error, setError] = useState<string | null>(null);
  const [version, setVersion] = useState(0);
  const joined = JSON.stringify(models);
  useEffect(() => {
    let isCurrent = true;
    api
      .getEffectivePrices(providerId, JSON.parse(joined) as string[])
      .then((list) => {
        if (!isCurrent) return;
        setPrices(
          Object.fromEntries(
            (list ?? []).map((item) => [item.model, item.basis])
          )
        );
        setError(null);
      })
      .catch((reason: api.AppError) => {
        if (isCurrent) setError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, [providerId, joined, version]);
  const reload = useCallback(() => setVersion((value) => value + 1), []);
  return { prices, error, reload };
}

export function ModelsSection({
  provider,
  state,
  editing,
  onEnterEdit,
}: {
  provider: ProviderView;
  state: ProviderDraftState;
  editing: boolean;
  onEnterEdit: (after?: () => void) => void;
}) {
  const { t } = useI18n();
  const { draft, errors, change } = state;
  const [opened, setOpened] = useState<Opened | null>(null);
  const models = listedModels(draft);
  const { prices, error, reload } = useEffectivePrices(provider.id, models);
  const close = () => setOpened(null);
  const modelListId = `models-${provider.id}`;
  const openAfterEdit = (kind: "read" | "add") => () =>
    onEnterEdit(() => setOpened({ kind }));

  return (
    <ProviderSection
      title={t("prov.models_title")}
      action={
        <>
          <Button onClick={openAfterEdit("read")}>
            <RefreshCw aria-hidden="true" className="h-4 w-4" />
            {t("prov.models_pull")}
          </Button>
          <Button kind="primary" onClick={openAfterEdit("add")}>
            <Plus aria-hidden="true" className="h-4 w-4" />
            {t("prov.models_add")}
          </Button>
        </>
      }
    >
      {editing && (
        <div className="flex flex-col gap-3 pb-2 pt-1">
          <datalist id={modelListId}>
            {models.map((model) => (
              <option key={model} value={model} />
            ))}
          </datalist>
          <Field
            label={t("prov.default_model")}
            error={errors.defaultModel ? t(errors.defaultModel) : null}
            hint={t("prov.default_model_hint")}
          >
            {({ id, describedBy }) => (
              <input
                id={id}
                list={modelListId}
                aria-describedby={describedBy}
                aria-invalid={Boolean(errors.defaultModel)}
                className="form-input"
                value={draft.defaultModel}
                onChange={(event) =>
                  change({ defaultModel: event.target.value })
                }
              />
            )}
          </Field>
          <Field
            label={t("prov.reasoning_model")}
            hint={t("prov.reasoning_model_hint")}
          >
            {({ id, describedBy }) => (
              <input
                id={id}
                list={modelListId}
                aria-describedby={describedBy}
                className="form-input"
                value={draft.reasoningModel}
                placeholder={t("prov.optional")}
                onChange={(event) =>
                  change({ reasoningModel: event.target.value })
                }
              />
            )}
          </Field>
        </div>
      )}
      {error && (
        <p role="alert" className="pb-2 text-xs text-error">
          {t("prov.price_failed", { error })}
        </p>
      )}
      {models.length === 0 ? (
        <p className="border-t border-border py-3 text-text-secondary">
          {t("prov.models_none")}
        </p>
      ) : (
        <ul>
          {models.map((model) => (
            <ModelRow
              key={model}
              model={model}
              state={state}
              editing={editing}
              price={error ? undefined : prices[model]}
              onOpen={setOpened}
              onRemove={() => change(removeModel(draft, model))}
            />
          ))}
        </ul>
      )}
      <p className="pt-2 text-xs text-text-muted">
        {t("prov.price_unit_note")}
      </p>

      {opened?.kind === "read" && (
        <ReadModelsDialog provider={provider} state={state} onClose={close} />
      )}
      {opened?.kind === "add" && (
        <AddModelDialog state={state} onClose={close} />
      )}
      {opened?.kind === "edit" && (
        <ModelDialog model={opened.model} state={state} onClose={close} />
      )}
      {opened?.kind === "price" && (
        <PriceDialog
          provider={provider}
          model={opened.model}
          current={prices[opened.model]}
          onChanged={reload}
          onClose={close}
        />
      )}
    </ProviderSection>
  );
}

function ModelRow({
  model,
  state,
  editing,
  price,
  onOpen,
  onRemove,
}: {
  model: string;
  state: ProviderDraftState;
  editing: boolean;
  price: CostBasis | null | undefined;
  onOpen: (opened: Opened) => void;
  onRemove: () => void;
}) {
  const { t } = useI18n();
  const { draft, change } = state;
  const isDefault = model === draft.defaultModel.trim();
  const isReasoning = model === draft.reasoningModel.trim();
  const own = draft.contextWindows[model];
  const contextWindow = own ?? catalogContextWindow(draft.type, model);
  const capabilities = draft.capabilities[model] ?? [];
  const mappedFrom = draft.mapping.find(
    (row) => row.to.trim() === model && row.from.trim()
  )?.from;
  const details = [
    contextWindow
      ? t("prov.model_context_value", {
          n: contextWindow.toLocaleString(),
        })
      : t("prov.unknown"),
    ...capabilities.map((capability) =>
      t(`prov.cap.${capability}`, capability)
    ),
    mappedFrom ? t("prov.model_mapped_from", { name: mappedFrom }) : "",
  ].filter(Boolean);

  return (
    <li className="flex min-w-0 flex-col gap-1 border-t border-border py-3">
      <div className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1">
        <span className="min-w-0 text-sm font-medium [overflow-wrap:anywhere]">
          {model}
        </span>
        {isDefault && <Tag tone="wait">{t("prov.tag.default")}</Tag>}
        {isReasoning && <Tag>{t("prov.tag.reasoning")}</Tag>}
        <span className="ml-auto flex flex-none flex-wrap items-center gap-1.5">
          {editing && !isDefault && (
            <button
              type="button"
              className="link text-xs"
              onClick={() => change({ defaultModel: model })}
            >
              {t("prov.make_default")}
            </button>
          )}
          {editing && !isReasoning && (
            <button
              type="button"
              className="link text-xs"
              onClick={() => change({ reasoningModel: model })}
            >
              {t("prov.make_reasoning")}
            </button>
          )}
          <button
            type="button"
            className="link text-xs tabular-nums"
            aria-label={t("prov.price_for", { name: model })}
            onClick={() => onOpen({ kind: "price", model })}
          >
            {price === undefined ? (
              "…"
            ) : price === null ? (
              <span className="text-warning">{t("prov.price_none")}</span>
            ) : (
              priceText(price)
            )}
          </button>
          {editing && (
            <>
              <IconButton
                icon={Pencil}
                label={t("prov.edit_model")}
                onClick={() => onOpen({ kind: "edit", model })}
              />
              <IconButton
                icon={Trash2}
                label={t("prov.remove_model")}
                disabled={isDefault}
                onClick={onRemove}
              />
            </>
          )}
        </span>
      </div>
      <div className="text-xs text-text-secondary">{details.join(" · ")}</div>
    </li>
  );
}
