import { useCallback, useEffect, useState } from "react";
import { MoreHorizontal } from "lucide-react";
import * as api from "@/lib/api";
import {
  Button,
  Field,
  IconButton,
  InspectorSection,
  Menu,
  MenuDivider,
  MenuItem,
  Tag,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type { CostBasis, ProviderView } from "@/lib/bindings";
import { AddModelDialog } from "./AddModelDialog";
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
          Object.fromEntries(list.map((item) => [item.model, item.basis]))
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
}: {
  provider: ProviderView;
  state: ProviderDraftState;
}) {
  const { t } = useI18n();
  const { draft, errors, change, update } = state;
  const [opened, setOpened] = useState<Opened | null>(null);
  const models = listedModels(draft);
  const { prices, error, reload } = useEffectivePrices(provider.id, models);
  const close = () => setOpened(null);
  const modelListId = `models-${provider.id}`;

  return (
    <InspectorSection
      title={t("prov.models")}
      action={
        <>
          <Button onClick={() => setOpened({ kind: "read" })}>
            {t("prov.models_read")}
          </Button>
          <Button onClick={() => setOpened({ kind: "add" })}>
            {t("prov.models_add")}
          </Button>
        </>
      }
    >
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
            onChange={(event) => change({ defaultModel: event.target.value })}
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
            onChange={(event) => change({ reasoningModel: event.target.value })}
          />
        )}
      </Field>
      {error && (
        <p role="alert" className="text-xs text-error">
          {t("prov.price_failed", { error })}
        </p>
      )}
      <table className="w-full table-fixed text-left">
        <thead className="text-xs text-text-muted">
          <tr>
            <th className="py-1 font-normal">{t("prov.col.model")}</th>
            <th className="w-[30%] py-1 pl-3 font-normal @max-[760px]/main:hidden">
              {t("prov.col.capabilities")}
            </th>
            <th className="w-20 py-1 pl-3 text-right font-normal">
              {t("prov.col.context")}
            </th>
            <th className="w-28 py-1 pl-3 text-right font-normal">
              {t("prov.col.price")}
            </th>
            <th className="w-9">
              <span className="sr-only">{t("ui.more")}</span>
            </th>
          </tr>
        </thead>
        <tbody>
          {models.map((model) => (
            <ModelRow
              key={model}
              model={model}
              state={state}
              price={error ? undefined : prices[model]}
              onOpen={setOpened}
              onRemove={() => update((current) => removeModel(current, model))}
            />
          ))}
        </tbody>
      </table>
      <p className="text-xs text-text-muted">{t("prov.price_unit_note")}</p>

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
    </InspectorSection>
  );
}

function ModelRow({
  model,
  state,
  price,
  onOpen,
  onRemove,
}: {
  model: string;
  state: ProviderDraftState;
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
  return (
    <tr className="border-t border-border align-top">
      <td className="py-1.5">
        <span className="flex flex-wrap items-center gap-x-2">
          <code className="min-w-0 font-mono text-xs [overflow-wrap:anywhere]">
            {model}
          </code>
          {isDefault && <Tag>{t("prov.tag.default")}</Tag>}
          {isReasoning && <Tag>{t("prov.tag.reasoning")}</Tag>}
        </span>
      </td>
      <td className="py-1.5 pl-3 text-xs text-text-secondary @max-[760px]/main:hidden">
        {capabilities.length > 0
          ? capabilities
              .map((capability) => t(`prov.cap.${capability}`, capability))
              .join(t("prov.list_join"))
          : t("prov.unknown")}
      </td>
      <td className="py-1.5 pl-3 text-right text-xs tabular-nums">
        {contextWindow ? contextWindow.toLocaleString() : t("prov.unknown")}
      </td>
      <td className="py-1.5 pl-3 text-right text-xs tabular-nums">
        {price === undefined ? (
          "…"
        ) : price === null ? (
          <span className="text-warning">{t("prov.price_none")}</span>
        ) : (
          <>
            {priceText(price)}
            {price.unit === "usd_per_request" && (
              <span className="block text-text-muted">
                {t("prov.price_per_request")}
              </span>
            )}
          </>
        )}
      </td>
      <td className="text-right">
        <Menu
          label={t("prov.model_actions", { name: model })}
          trigger={(props) => (
            <IconButton
              {...props}
              icon={MoreHorizontal}
              label={t("prov.model_actions", { name: model })}
            />
          )}
        >
          {(close) => {
            const pick = (run: () => void) => () => {
              close();
              run();
            };
            return (
              <>
                <MenuItem
                  disabled={isDefault}
                  onClick={pick(() => change({ defaultModel: model }))}
                >
                  {t("prov.make_default")}
                </MenuItem>
                <MenuItem
                  disabled={isReasoning}
                  onClick={pick(() => change({ reasoningModel: model }))}
                >
                  {t("prov.make_reasoning")}
                </MenuItem>
                <MenuItem onClick={pick(() => onOpen({ kind: "edit", model }))}>
                  {t("prov.edit_model")}
                </MenuItem>
                <MenuItem
                  onClick={pick(() => onOpen({ kind: "price", model }))}
                >
                  {t("prov.edit_price")}
                </MenuItem>
                <MenuDivider />
                <MenuItem danger disabled={isDefault} onClick={pick(onRemove)}>
                  {t("prov.remove_model")}
                </MenuItem>
              </>
            );
          }}
        </Menu>
      </td>
    </tr>
  );
}
