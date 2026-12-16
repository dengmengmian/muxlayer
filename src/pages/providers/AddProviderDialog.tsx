import { useCallback, useEffect, useState } from "react";
import { Eye, EyeOff } from "lucide-react";
import * as api from "@/lib/api";
import {
  Button,
  Dialog,
  Field,
  IconButton,
  Loading,
  Notice,
  Segmented,
  Switch,
} from "@/components/ui";
import {
  PROVIDER_PRESETS,
  resolveProviderPresetForKey,
} from "@/data/providerPresets";
import { useI18n } from "@/lib/i18n";
import { detectProviderType } from "@/lib/keyDetection";
import {
  CUSTOM_PROVIDER,
  PROVIDER_TYPES,
  providerTypeLabel,
  type CreateProviderInput,
} from "@/types/provider";
import type { LocalEndpoint, ProviderView } from "@/lib/bindings";
import { uniqueName } from "./model";

const DEFAULT_TIMEOUT_SECONDS = 120;

interface DialogProps {
  takenNames: string[];
  initialTab?: "key" | "local";
  onClose: () => void;
  onCreated: (created: ProviderView) => Promise<void>;
}

/// 新增只登记供应商，不加入任何线路，所以不会影响正在走的请求。
export function AddProviderDialog({
  takenNames,
  initialTab = "key",
  onClose,
  onCreated,
}: DialogProps) {
  const { t } = useI18n();
  const [tab, setTab] = useState<"key" | "local">(initialTab);
  const [isBusy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const create = async (input: CreateProviderInput) => {
    setBusy(true);
    setError(null);
    try {
      await onCreated(await api.createProvider(input));
    } catch (reason) {
      setError((reason as api.AppError).message);
      setBusy(false);
    }
  };
  const shared = { takenNames, isBusy, error, onCreate: create };
  return (
    <Dialog
      open
      title={t("prov.add")}
      onClose={onClose}
      locked={isBusy}
      footer={
        tab === "key" ? (
          <KeyFooter isBusy={isBusy} onClose={onClose} />
        ) : undefined
      }
    >
      <div>
        <Segmented
          label={t("prov.add_way")}
          value={tab}
          disabled={isBusy}
          options={[
            ["key", t("prov.add_by_key")],
            ["local", t("prov.add_local")],
          ]}
          onChange={(next) => {
            setTab(next);
            setError(null);
          }}
        />
      </div>
      {tab === "key" ? <KeyForm {...shared} /> : <LocalModels {...shared} />}
    </Dialog>
  );
}

const FORM_ID = "add-provider";

function KeyFooter({
  isBusy,
  onClose,
}: {
  isBusy: boolean;
  onClose: () => void;
}) {
  const { t } = useI18n();
  return (
    <>
      <Button disabled={isBusy} onClick={onClose}>
        {t("ui.cancel")}
      </Button>
      <Button kind="primary" type="submit" form={FORM_ID} busy={isBusy}>
        {t("prov.add_and_test")}
      </Button>
    </>
  );
}

interface TabProps {
  takenNames: string[];
  isBusy: boolean;
  error: string | null;
  onCreate: (input: CreateProviderInput) => Promise<void>;
}

const labelOf = (type: string, locale: string) =>
  providerTypeLabel(type, locale);

function KeyForm({ takenNames, isBusy, error, onCreate }: TabProps) {
  const { t, locale } = useI18n();
  const [key, setKey] = useState("");
  const [isKeyShown, setKeyShown] = useState(false);
  const [chosenType, setChosenType] = useState<string | null>(null);
  const [name, setName] = useState<string | null>(null);
  const [baseUrl, setBaseUrl] = useState("");
  const [model, setModel] = useState<string | null>(null);
  const [needsKey, setNeedsKey] = useState(true);
  const [isChecked, setChecked] = useState(false);

  const type = chosenType ?? detectProviderType(key);
  const isCustom = type === CUSTOM_PROVIDER;
  const preset = type ? resolveProviderPresetForKey(type, key.trim()) : null;
  const shownName =
    name ??
    (type && !isCustom ? uniqueName(labelOf(type, locale), takenNames) : "");
  const shownModel = model ?? (isCustom ? "" : (preset?.defaultModel ?? ""));
  const isKeyNeeded = !isCustom || needsKey;
  const missing = {
    key: isKeyNeeded && !key.trim(),
    type: !type,
    name: !shownName.trim(),
    baseUrl: isCustom && !baseUrl.trim(),
    model: !shownModel.trim(),
  };
  const isTaken = takenNames.some(
    (item) => item.toLowerCase() === shownName.trim().toLowerCase()
  );
  const errorOf = (field: keyof typeof missing) =>
    isChecked && missing[field] ? t("prov.error.required") : null;

  const submit = (event: React.FormEvent) => {
    event.preventDefault();
    setChecked(true);
    if (isBusy || !type || Object.values(missing).some(Boolean)) return;
    void onCreate({
      name: shownName.trim(),
      provider_type: type,
      base_url: isCustom ? baseUrl.trim() : (preset?.baseUrl ?? ""),
      api_key: isKeyNeeded ? key.trim() : null,
      requires_api_key: isKeyNeeded,
      default_model: shownModel.trim(),
      reasoning_model: isCustom ? null : (preset?.reasoningModel ?? null),
      protocol: JSON.stringify(
        preset?.protocols ?? ["openai_chat_completions"]
      ),
      anthropic_base_url: preset?.anthropicBaseUrl || null,
      responses_base_url: preset?.responsesBaseUrl || null,
      extra_headers: preset?.extraHeaders || null,
      auto_cache_control: type === "anthropic" || !!preset?.anthropicBaseUrl,
      timeout_seconds: DEFAULT_TIMEOUT_SECONDS,
      enabled: true,
    });
  };

  return (
    <form id={FORM_ID} onSubmit={submit} className="flex flex-col gap-3.5">
      {isKeyNeeded && (
        <Field
          label={t("prov.key")}
          hint={t("prov.add_key_hint")}
          error={errorOf("key")}
        >
          {({ id, describedBy }) => (
            <>
              <input
                id={id}
                aria-describedby={describedBy}
                data-autofocus
                autoComplete="off"
                spellCheck={false}
                type={isKeyShown ? "text" : "password"}
                className="form-input font-mono"
                value={key}
                onChange={(event) => setKey(event.target.value)}
              />
              <IconButton
                icon={isKeyShown ? EyeOff : Eye}
                label={t(isKeyShown ? "prov.key_hide" : "prov.key_show", {
                  n: "",
                })}
                onClick={() => setKeyShown(!isKeyShown)}
              />
            </>
          )}
        </Field>
      )}
      <Field
        label={t("prov.type")}
        error={errorOf("type")}
        hint={
          key.trim() && !type
            ? t("prov.add_unknown_key")
            : !chosenType && type
              ? t("prov.add_guessed")
              : null
        }
      >
        {({ id, describedBy }) => (
          <select
            id={id}
            aria-describedby={describedBy}
            className="form-input"
            value={type ?? ""}
            onChange={(event) => {
              setChosenType(event.target.value);
              setModel(null);
            }}
          >
            <option value="" disabled>
              {t("prov.add_pick_type")}
            </option>
            {PROVIDER_TYPES.filter(
              (item) =>
                item.value === CUSTOM_PROVIDER || PROVIDER_PRESETS[item.value]
            ).map((item) => (
              <option key={item.value} value={item.value}>
                {item.value === CUSTOM_PROVIDER
                  ? t("prov.type_custom")
                  : providerTypeLabel(item.value, locale)}
              </option>
            ))}
          </select>
        )}
      </Field>
      {type && (
        <>
          {isCustom && (
            <Field
              label={t("prov.base_url")}
              hint={t("prov.base_url_hint")}
              error={errorOf("baseUrl")}
            >
              {({ id, describedBy }) => (
                <input
                  id={id}
                  aria-describedby={describedBy}
                  className="form-input"
                  placeholder="https://api.example.com"
                  value={baseUrl}
                  onChange={(event) => setBaseUrl(event.target.value)}
                />
              )}
            </Field>
          )}
          <Field
            label={t("prov.name")}
            error={errorOf("name")}
            hint={isTaken ? t("prov.name_taken") : null}
          >
            {({ id, describedBy }) => (
              <input
                id={id}
                aria-describedby={describedBy}
                className="form-input"
                value={shownName}
                onChange={(event) => setName(event.target.value)}
              />
            )}
          </Field>
          <Field
            label={t("prov.default_model")}
            error={errorOf("model")}
            hint={t("prov.add_model_hint")}
          >
            {({ id, describedBy }) => (
              <input
                id={id}
                aria-describedby={describedBy}
                className="form-input"
                value={shownModel}
                onChange={(event) => setModel(event.target.value)}
              />
            )}
          </Field>
          {isCustom && (
            <div className="flex items-center gap-2">
              <Switch
                label={t("prov.no_key")}
                checked={!needsKey}
                onChange={(isOn) => setNeedsKey(!isOn)}
              />
              <span>{t("prov.no_key")}</span>
            </div>
          )}
        </>
      )}
      <p className="text-xs text-text-secondary">{t("prov.add_note")}</p>
      {error && <Notice tone="bad">{error}</Notice>}
    </form>
  );
}

function LocalModels({ takenNames, isBusy, error, onCreate }: TabProps) {
  const { t } = useI18n();
  const [found, setFound] = useState<LocalEndpoint[] | null>(null);
  const [isScanning, setScanning] = useState(false);
  const [scanError, setScanError] = useState<string | null>(null);
  const [picked, setPicked] = useState<Record<string, string>>({});

  const scan = useCallback(async () => {
    setScanning(true);
    setScanError(null);
    try {
      setFound(await api.discoverLocalEndpoints());
    } catch (reason) {
      setScanError((reason as api.AppError).message);
    } finally {
      setScanning(false);
    }
  }, []);
  useEffect(() => {
    void scan();
  }, [scan]);

  const add = (endpoint: LocalEndpoint, model: string) =>
    onCreate({
      name: uniqueName(endpoint.name, takenNames),
      provider_type: endpoint.provider_type,
      base_url: endpoint.base_url,
      requires_api_key: false,
      default_model: model,
      supported_models: JSON.stringify(endpoint.models),
      protocol: JSON.stringify(["openai_chat_completions"]),
      timeout_seconds: DEFAULT_TIMEOUT_SECONDS,
      enabled: true,
    });

  const running = (found ?? []).filter((endpoint) => endpoint.reachable);
  return (
    <div className="flex flex-col gap-3 pb-3">
      <div className="flex items-center gap-2">
        <p className="min-w-0 flex-1 text-text-secondary">
          {t("prov.local_note")}
        </p>
        <Button busy={isScanning} disabled={isBusy} onClick={() => void scan()}>
          {t("prov.local_scan")}
        </Button>
      </div>
      {(scanError ?? error) && <Notice tone="bad">{scanError ?? error}</Notice>}
      {!found && isScanning && <Loading className="px-0" />}
      {found && running.length === 0 && <p>{t("prov.local_none")}</p>}
      <ul>
        {running.map((endpoint) => {
          const model = picked[endpoint.base_url] ?? endpoint.models[0] ?? "";
          return (
            <li
              key={endpoint.base_url}
              className="flex flex-wrap items-center gap-2 border-t border-border py-2"
            >
              <div className="min-w-0 flex-1 basis-40">
                <div className="font-semibold">{endpoint.name}</div>
                <div className="truncate text-xs text-text-secondary">
                  {endpoint.base_url}
                </div>
              </div>
              {endpoint.models.length > 0 ? (
                <select
                  className="form-input max-w-48"
                  aria-label={t("prov.local_model", { name: endpoint.name })}
                  value={model}
                  onChange={(event) =>
                    setPicked({
                      ...picked,
                      [endpoint.base_url]: event.target.value,
                    })
                  }
                >
                  {endpoint.models.map((item) => (
                    <option key={item}>{item}</option>
                  ))}
                </select>
              ) : (
                <span className="text-text-muted">
                  {t("prov.local_no_model")}
                </span>
              )}
              <Button
                kind="primary"
                disabled={!model || isBusy}
                aria-label={t("prov.local_add", { name: endpoint.name })}
                onClick={() => void add(endpoint, model)}
              >
                {t("prov.local_add_short")}
              </Button>
            </li>
          );
        })}
      </ul>
    </div>
  );
}
