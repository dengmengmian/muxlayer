import { useState } from "react";
import { Eye, EyeOff, Trash2 } from "lucide-react";
import { Button, Field, IconButton, Switch } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import {
  CUSTOM_PROVIDER,
  PROTOCOLS,
  PROVIDER_TYPES,
  providerTypeLabel,
} from "@/types/provider";
import type { ProviderView } from "@/lib/bindings";
import { ProviderSection } from "./DetailSection";
import type { ProviderDraft } from "./model";
import type { ProviderDraftState } from "./useProviderDraft";

type UrlField = "baseUrl" | "anthropicBaseUrl" | "responsesBaseUrl";

const PROTOCOL_URL: Record<string, UrlField> = {
  openai_chat_completions: "baseUrl",
  openai_responses: "responsesBaseUrl",
  anthropic_messages: "anthropicBaseUrl",
};

export function ConnectionSection({
  provider,
  state,
}: {
  provider: ProviderView;
  state: ProviderDraftState;
}) {
  const { t, locale } = useI18n();
  const { draft, errors, change } = state;
  const errorOf = (field: keyof ProviderDraft) =>
    errors[field] ? t(errors[field]) : null;
  return (
    <ProviderSection title={t("prov.connection")}>
      <div className="flex flex-col gap-3 pt-1">
        <Field label={t("prov.name")} error={errorOf("name")}>
          {({ id, describedBy }) => (
            <input
              id={id}
              aria-describedby={describedBy}
              aria-invalid={Boolean(errors.name)}
              className="form-input"
              value={draft.name}
              onChange={(event) => change({ name: event.target.value })}
            />
          )}
        </Field>
        <Field label={t("prov.type")}>
          {({ id }) => (
            <select
              id={id}
              className="form-input"
              value={draft.type}
              onChange={(event) => change({ type: event.target.value })}
            >
              {!PROVIDER_TYPES.some((type) => type.value === draft.type) && (
                <option value={draft.type}>{draft.type}</option>
              )}
              {PROVIDER_TYPES.map((type) => (
                <option key={type.value} value={type.value}>
                  {type.value === CUSTOM_PROVIDER
                    ? t("prov.type_custom")
                    : providerTypeLabel(type.value, locale)}
                </option>
              ))}
            </select>
          )}
        </Field>
        <KeysField provider={provider} state={state} />
        <Field
          label={t("prov.base_url")}
          error={errorOf("baseUrl")}
          hint={t("prov.base_url_hint")}
        >
          {({ id, describedBy }) => (
            <input
              id={id}
              aria-describedby={describedBy}
              aria-invalid={Boolean(errors.baseUrl)}
              className="form-input"
              value={draft.baseUrl}
              placeholder="https://api.example.com"
              onChange={(event) => change({ baseUrl: event.target.value })}
            />
          )}
        </Field>
        <div
          role="group"
          aria-labelledby="provider-protocols-label"
          className="grid grid-cols-[116px_minmax(0,1fr)] gap-x-3 gap-y-1"
        >
          <span id="provider-protocols-label" className="text-text-secondary">
            {t("prov.protocols")}
          </span>
          <div className="flex min-w-0 flex-col gap-2">
            {PROTOCOLS.map((protocol) => (
              <ProtocolRow
                key={protocol.value}
                value={protocol.value}
                label={protocol.label}
                state={state}
              />
            ))}
            <p className="text-xs text-text-muted">
              {t("prov.protocols_hint")}
            </p>
          </div>
        </div>
      </div>
    </ProviderSection>
  );
}

function ProtocolRow({
  value,
  label,
  state,
}: {
  value: string;
  label: string;
  state: ProviderDraftState;
}) {
  const { t } = useI18n();
  const { draft, change } = state;
  const isOn = draft.protocols.includes(value);
  const isLast = isOn && draft.protocols.length === 1;
  const urlField = PROTOCOL_URL[value];
  return (
    <div className="grid grid-cols-[220px_minmax(0,1fr)] items-center gap-x-3 gap-y-1 max-[720px]:grid-cols-1">
      <label className="flex min-w-0 items-center gap-2">
        <input
          type="checkbox"
          checked={isOn}
          disabled={isLast}
          onChange={(event) =>
            change({
              protocols: event.target.checked
                ? [...draft.protocols, value]
                : draft.protocols.filter((item) => item !== value),
            })
          }
        />
        {label}
      </label>
      {isOn && urlField !== "baseUrl" && (
        <input
          className="form-input min-w-0"
          aria-label={t("prov.protocol_url", { name: label })}
          placeholder={t("prov.protocol_url_same")}
          value={draft[urlField]}
          onChange={(event) => change({ [urlField]: event.target.value })}
        />
      )}
    </div>
  );
}

function KeysField({
  provider,
  state,
}: {
  provider: ProviderView;
  state: ProviderDraftState;
}) {
  const { t } = useI18n();
  const { draft, change, keys } = state;
  const [shown, setShown] = useState<number | null>(null);
  return (
    <div className="grid grid-cols-[116px_minmax(0,1fr)] gap-x-3">
      <span className="pt-1 text-text-secondary">{t("prov.keys")}</span>
      <div className="flex min-w-0 flex-col items-start gap-1.5">
        {draft.requiresKey && draft.keys === null && (
          <div className="flex w-full flex-wrap items-center gap-2">
            <code className="min-w-0 truncate font-mono text-xs">
              {provider.masked_api_key ?? t("prov.keys_none")}
            </code>
            <Button busy={keys.isLoading} onClick={() => void keys.load()}>
              {t(provider.masked_api_key ? "prov.keys_edit" : "prov.keys_add")}
            </Button>
          </div>
        )}
        {keys.error && (
          <p role="alert" className="text-xs text-error">
            {t("prov.keys_failed", { error: keys.error })}
          </p>
        )}
        {draft.requiresKey &&
          draft.keys?.map((key, index) => (
            <div key={index} className="flex w-full items-center gap-1">
              <input
                className="form-input font-mono"
                type={shown === index ? "text" : "password"}
                autoComplete="off"
                spellCheck={false}
                aria-label={t("prov.key_n", { n: index + 1 })}
                value={key}
                onChange={(event) =>
                  keys.change(
                    (draft.keys ?? []).map((item, position) =>
                      position === index ? event.target.value : item
                    )
                  )
                }
              />
              <IconButton
                icon={shown === index ? EyeOff : Eye}
                label={t(shown === index ? "prov.key_hide" : "prov.key_show", {
                  n: index + 1,
                })}
                onClick={() => setShown(shown === index ? null : index)}
              />
              <IconButton
                icon={Trash2}
                label={t("prov.key_remove", { n: index + 1 })}
                onClick={() => {
                  setShown(null);
                  keys.change(
                    (draft.keys ?? []).filter(
                      (_, position) => position !== index
                    )
                  );
                }}
              />
            </div>
          ))}
        {draft.requiresKey && draft.keys !== null && (
          <>
            <Button onClick={() => keys.change([...(draft.keys ?? []), ""])}>
              {t("prov.key_more")}
            </Button>
            <p className="text-xs text-text-muted">{t("prov.keys_hint")}</p>
          </>
        )}
        <div className="flex items-center gap-2 pt-1">
          <Switch
            label={t("prov.no_key")}
            checked={!draft.requiresKey}
            onChange={(isOn) => change({ requiresKey: !isOn })}
          />
          <span>{t("prov.no_key")}</span>
          <span className="text-xs text-text-muted">
            {t("prov.no_key_hint")}
          </span>
        </div>
      </div>
    </div>
  );
}
