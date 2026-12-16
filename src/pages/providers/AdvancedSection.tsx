import { useState } from "react";
import { useNavigate } from "react-router-dom";
import * as api from "@/lib/api";
import { Button, Field, Notice, Switch, useConfirm } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useProviders } from "@/store/global";
import type { ProviderTestResult, ProviderView } from "@/lib/bindings";
import { ProviderSection, ReadRow } from "./DetailSection";
import { testErrorKey } from "./model";
import type { ProviderDraftState } from "./useProviderDraft";

const TYPES_WITH_TIP = [
  "deepseek",
  "kimi",
  "moonshot",
  "mimo",
  "minimax",
  "sensenova",
  "glm",
  "dashscope",
  "volcengine",
  "custom_openai_compatible",
];

const speaksAnthropic = (provider: ProviderView) =>
  provider.provider_type === "anthropic" ||
  Boolean(provider.anthropic_base_url?.trim());

export function AdvancedSection({
  provider,
  state,
}: {
  provider: ProviderView;
  state: ProviderDraftState;
}) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const { draft, errors, change } = state;
  const cache =
    draft.type === "anthropic" || Boolean(draft.anthropicBaseUrl.trim());
  return (
    <ProviderSection title={t("prov.advanced")}>
      <div className="flex flex-col gap-3 pt-1">
        <Field
          label={t("prov.timeout")}
          error={errors.timeout ? t(errors.timeout) : null}
          hint={t("prov.timeout_hint")}
        >
          {({ id, describedBy }) => (
            <input
              id={id}
              aria-describedby={describedBy}
              aria-invalid={Boolean(errors.timeout)}
              inputMode="numeric"
              className="form-input max-w-32"
              value={draft.timeout}
              onChange={(event) => change({ timeout: event.target.value })}
            />
          )}
        </Field>
        <Field
          label={t("prov.headers")}
          error={errors.headers ? t(errors.headers) : null}
          hint={t("prov.headers_hint")}
        >
          {({ id, describedBy }) => (
            <textarea
              id={id}
              rows={2}
              spellCheck={false}
              aria-describedby={describedBy}
              aria-invalid={Boolean(errors.headers)}
              className="form-input font-mono text-xs"
              placeholder='{"User-Agent": "KimiCLI/1.40.0"}'
              value={draft.headers}
              onChange={(event) => change({ headers: event.target.value })}
            />
          )}
        </Field>
        {cache && (
          <Field label={t("prov.cache")} hint={t("prov.cache_hint")}>
            {() => (
              <Switch
                label={t("prov.cache")}
                checked={draft.autoCache}
                onChange={(autoCache) => change({ autoCache })}
              />
            )}
          </Field>
        )}
        <Probes
          provider={provider}
          canProbeCache={cache}
          isDirty={state.isDirty}
        />
        {TYPES_WITH_TIP.includes(draft.type) && (
          <div className="text-xs text-text-secondary">
            {t(`prov.tip.${draft.type}`)}{" "}
            <button
              type="button"
              className="link"
              onClick={() => navigate("/settings/gateway")}
            >
              {t("prov.tip_open")}
            </button>
          </div>
        )}
      </div>
    </ProviderSection>
  );
}

/// 只读的高级项：推理模型、附加请求头、缓存和两项探测。
export function AdvancedView({ provider }: { provider: ProviderView }) {
  const { t } = useI18n();
  const cache = speaksAnthropic(provider);
  const headers = provider.extra_headers?.trim();
  return (
    <ProviderSection title={t("prov.advanced")}>
      {provider.reasoning_model && (
        <ReadRow label={t("prov.reasoning_model")}>
          <code className="font-mono text-xs">{provider.reasoning_model}</code>
        </ReadRow>
      )}
      {headers && (
        <ReadRow label={t("prov.headers")}>
          <code
            title={headers}
            className="max-w-full truncate font-mono text-xs"
          >
            {headers}
          </code>
        </ReadRow>
      )}
      {cache && (
        <ReadRow label={t("prov.cache")}>
          {provider.auto_cache_control === false ? t("prov.off") : t("prov.on")}
        </ReadRow>
      )}
      <Probes provider={provider} canProbeCache={cache} isDirty={false} />
    </ProviderSection>
  );
}

type ProbeKind = "vision" | "cache";

/// 这两项会真的发请求，可能花钱，所以先问。
export function Probes({
  provider,
  canProbeCache,
  isDirty,
}: {
  provider: ProviderView;
  canProbeCache: boolean;
  isDirty: boolean;
}) {
  const { t } = useI18n();
  const [ask, dialog] = useConfirm();
  const [failure, setFailure] = useState<ProviderTestResult | null>(null);
  const known: Record<ProbeKind, boolean | null> = {
    vision: provider.supports_vision,
    cache: provider.supports_cache,
  };
  const run: Record<ProbeKind, (id: string) => Promise<ProviderTestResult>> = {
    vision: api.detectProviderVision,
    cache: api.detectProviderCache,
  };
  const start = (kind: ProbeKind) =>
    ask({
      title: t(`prov.probe_${kind}`),
      body: t("prov.probe_cost"),
      confirmLabel: t("prov.probe_run"),
      run: async () => {
        const result = await run[kind](provider.id);
        setFailure(result.success ? null : result);
        await useProviders.getState().refetch();
      },
    });
  const kinds: ProbeKind[] = canProbeCache ? ["vision", "cache"] : ["vision"];
  return (
    <>
      {kinds.map((kind) => (
        <ReadRow key={kind} label={t(`prov.${kind}_label`)}>
          <span>
            {t(
              known[kind] === null
                ? "prov.probe_unknown"
                : known[kind]
                  ? "prov.probe_yes"
                  : "prov.probe_no"
            )}
          </span>
          <Button
            disabled={isDirty}
            title={isDirty ? t("prov.save_first") : undefined}
            onClick={() => start(kind)}
          >
            {t("prov.probe_again")}
          </Button>
        </ReadRow>
      ))}
      {failure && (
        <Notice tone="bad">
          {t(testErrorKey(failure.error_code))}
          <p className="text-xs">{failure.message}</p>
        </Notice>
      )}
      {dialog}
    </>
  );
}
