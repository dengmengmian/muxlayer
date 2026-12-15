import { useState } from "react";
import { useNavigate } from "react-router-dom";
import * as api from "@/lib/api";
import {
  Button,
  Field,
  InspectorSection,
  Notice,
  Switch,
  useConfirm,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useProviders } from "@/store/global";
import type { ProviderTestResult, ProviderView } from "@/lib/bindings";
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
  const speaksAnthropic =
    draft.type === "anthropic" || Boolean(draft.anthropicBaseUrl.trim());
  return (
    <InspectorSection title={t("prov.advanced")}>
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
      {speaksAnthropic && (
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
        canProbeCache={speaksAnthropic}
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
    </InspectorSection>
  );
}

type ProbeKind = "vision" | "cache";

/// 这两项会真的发请求，可能花钱，所以先问。
function Probes({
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
        <div
          key={kind}
          className="grid grid-cols-[116px_minmax(0,1fr)] items-center gap-x-3"
        >
          <span className="text-text-secondary">{t(`prov.${kind}_label`)}</span>
          <span className="flex flex-wrap items-center gap-2">
            {t(
              known[kind] === null
                ? "prov.probe_unknown"
                : known[kind]
                  ? "prov.probe_yes"
                  : "prov.probe_no"
            )}
            <Button
              disabled={isDirty}
              title={isDirty ? t("prov.save_first") : undefined}
              onClick={() => start(kind)}
            >
              {t("prov.probe_again")}
            </Button>
          </span>
        </div>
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
