import { useState } from "react";
import { useNavigate } from "react-router-dom";
import { ArrowUpRight, Trash2 } from "lucide-react";
import * as api from "@/lib/api";
import { Button, Dot, Notice, useConfirm, type Tone } from "@/components/ui";
import { useLineText } from "@/pages/lines/useLineText";
import { useI18n } from "@/lib/i18n";
import { formatLatency } from "@/lib/utils";
import { useLines } from "@/store/lines";
import { useProviders } from "@/store/global";
import type {
  MemberState,
  ProviderDeleteImpact,
  ProviderView,
  RouteDeleteImpact,
} from "@/lib/bindings";
import { providerTypeLabel } from "@/types/provider";
import { AdvancedView } from "./AdvancedSection";
import { DeleteProviderDialog } from "./DeleteProviderDialog";
import { ProviderSection, ReadRow } from "./DetailSection";
import { useProviderHealth } from "./HealthSection";
import { NetworkExitDialog } from "./NetworkExitDialog";
import { LinesSection } from "./LinesSection";
import type { ProviderDraftState } from "./useProviderDraft";

/// 只读的「连接」标签页：用在哪里、连接参数、高级项、近期表现和运行状态。
export function ConnectionView({
  provider,
  state,
  onDeleted,
}: {
  provider: ProviderView;
  state: ProviderDraftState;
  onDeleted: () => void;
}) {
  const { t, locale } = useI18n();
  const navigate = useNavigate();
  const { protocol } = useLineText();
  const { data, error, reload } = useProviderHealth(provider);
  const [ask, confirmDialog] = useConfirm();
  const [actionError, setActionError] = useState<string | null>(null);
  const [showExit, setShowExit] = useState(false);
  const [isDeleting, setDeleting] = useState(false);
  const [isResetting, setResetting] = useState(false);

  const guarded = async (run: () => Promise<void>) => {
    setActionError(null);
    try {
      await run();
    } catch (reason) {
      setActionError((reason as api.AppError).message);
    }
  };
  const setEnabled = async (enabled: boolean) => {
    await api.updateProvider(provider.id, { enabled });
    await useProviders.getState().refetch();
    void useLines.getState().refresh();
  };
  const resetCooldown = () =>
    guarded(async () => {
      setResetting(true);
      try {
        await api.resetProviderRuntimeStatus(provider.id);
        reload();
        void useLines.getState().refresh();
      } finally {
        setResetting(false);
      }
    });
  const disable = () =>
    guarded(async () => {
      const impact = await api.previewProviderDelete(provider.id);
      ask({
        title: t("prov.disable_title", { name: provider.name }),
        body: <DisableImpact impact={impact} providerId={provider.id} />,
        confirmLabel: t("prov.disable"),
        danger: true,
        run: () => setEnabled(false),
      });
    });
  const makeFallback = () =>
    ask({
      title: t("prov.fallback_title", { name: provider.name }),
      body: t("prov.fallback_body"),
      confirmLabel: t("prov.fallback"),
      run: async () => {
        await api.setActiveProvider(provider.id);
        await useProviders.getState().refetch();
        void useLines.getState().refresh();
      },
    });

  const runtime = data?.runtime ?? null;
  const isCooling = Boolean(runtime?.cooldown_until);
  const isUnavailable =
    runtime !== null &&
    (!runtime.available || runtime.quota_exhausted || isCooling);
  const runtimeTone: Tone = !data ? "neutral" : isUnavailable ? "warn" : "live";
  const runtimeText = !data
    ? error
      ? t("prov.unknown")
      : t("ui.loading")
    : !runtime
      ? t("prov.runtime_ok")
      : runtime.quota_exhausted
        ? t("prov.runtime_quota")
        : isCooling
          ? t("prov.cooling")
          : runtime.available
            ? t("prov.runtime_ok")
            : t("prov.runtime_paused");
  const keyText = !provider.requires_api_key
    ? t("prov.no_key")
    : provider.masked_api_key || t("prov.keys_none");
  const protocols = state.draft.protocols.map(protocol);
  const h24Failed =
    (data?.health.h24_total ?? 0) - (data?.health.h24_success ?? 0);

  return (
    <div className="flex min-w-0 flex-col">
      <LinesSection provider={provider} />

      <ProviderSection title={t("prov.connection_settings")}>
        <ReadRow label={t("prov.kind")}>
          {providerTypeLabel(provider.provider_type, locale)}
        </ReadRow>
        <ReadRow label={t("prov.keys")}>
          <code className="font-mono text-xs">{keyText}</code>
        </ReadRow>
        <ReadRow label={t("prov.default_model")}>
          <code className="font-mono text-xs">{provider.default_model}</code>
        </ReadRow>
        <ReadRow label={t("prov.timeout_label")}>
          {provider.timeout_seconds} s
        </ReadRow>
        <ReadRow label={t("prov.protocols")}>
          {protocols.length > 0
            ? protocols.join(t("prov.list_join"))
            : t("prov.unknown")}
        </ReadRow>
        <ReadRow label={t("net.ai.exit")}>
          <Button onClick={() => setShowExit(true)}>
            {t("net.ai.configure")}
          </Button>
        </ReadRow>
      </ProviderSection>
      {showExit && (
        <NetworkExitDialog
          provider={provider}
          onClose={() => setShowExit(false)}
        />
      )}

      <AdvancedView provider={provider} />

      <ProviderSection
        title={t("prov.usage")}
        action={
          <button
            type="button"
            className="link inline-flex items-center gap-1 text-xs"
            onClick={() => navigate("/usage")}
          >
            {t("prov.view_usage")}
            <ArrowUpRight aria-hidden="true" className="h-3.5 w-3.5" />
          </button>
        }
      >
        {error && (
          <Notice
            tone="bad"
            action={<Button onClick={reload}>{t("ui.retry")}</Button>}
          >
            {error}
          </Notice>
        )}
        {!data && !error && (
          <p className="text-text-muted">{t("ui.loading")}</p>
        )}
        {data && (
          <ReadRow label={t("prov.usage_day")}>
            {data.health.h24_total === 0 ? (
              <span className="text-text-secondary">
                {t("prov.usage_none")}
              </span>
            ) : (
              <>
                <span>
                  {t("prov.recent_requests", {
                    n: data.health.h24_total,
                    failed: h24Failed,
                  })}
                </span>
                <span className="text-text-secondary">
                  {t("prov.recent_avg", {
                    ms: formatLatency(data.health.h24_avg_latency_ms),
                  })}
                </span>
              </>
            )}
          </ReadRow>
        )}
        <ReadRow label={t("prov.runtime_status")}>
          <Dot tone={runtimeTone} />
          <span>{runtimeText}</span>
          {isUnavailable ? (
            <Button busy={isResetting} onClick={() => void resetCooldown()}>
              {t("prov.restore_now")}
            </Button>
          ) : (
            <Button disabled>{t("prov.reset_cooldown")}</Button>
          )}
        </ReadRow>
        <ReadRow label={t("prov.global_fallback")}>
          {provider.is_active ? (
            <span className="text-text-secondary">
              {t("prov.fallback_already")}
            </span>
          ) : (
            <Button
              disabled={!provider.enabled}
              onClick={() => void makeFallback()}
            >
              {t("prov.fallback")}
            </Button>
          )}
        </ReadRow>
        <ReadRow label={t("prov.enabled_state")}>
          <Dot tone={provider.enabled ? "live" : "neutral"} />
          <span>
            {t(provider.enabled ? "prov.state_enabled" : "prov.avail.disabled")}
          </span>
          <Button
            onClick={() =>
              void (provider.enabled
                ? disable()
                : guarded(() => setEnabled(true)))
            }
          >
            {t(provider.enabled ? "prov.disable_open" : "prov.enable")}
          </Button>
        </ReadRow>
        {actionError && (
          <p role="alert" className="pt-2 text-error">
            {actionError}
          </p>
        )}
      </ProviderSection>

      <div className="pt-4">
        <button
          type="button"
          className="link inline-flex items-center gap-1.5"
          onClick={() => setDeleting(true)}
        >
          <Trash2 aria-hidden="true" className="h-4 w-4" />
          {t("prov.delete_provider")}
        </button>
      </div>

      {isDeleting && (
        <DeleteProviderDialog
          provider={provider}
          onClose={() => setDeleting(false)}
          onDeleted={onDeleted}
        />
      )}
      {confirmDialog}
    </div>
  );
}

/// 这些状态的供应商接不了请求，停用后顶不上来。
const UNUSABLE_STATES: MemberState[] = [
  "disabled_in_line",
  "provider_disabled",
  "missing_credential",
  "invalid_conditions",
];

function DisableImpact({
  impact,
  providerId,
}: {
  impact: ProviderDeleteImpact;
  providerId: string;
}) {
  const { t } = useI18n();
  const { lineName } = useLineText();
  const overview = useLines((s) => s.value);
  const inUse = impact.routes.filter((route) => route.in_effect);
  if (inUse.length === 0) return <p>{t("prov.disable_unused")}</p>;
  const isLeftEmpty = (route: RouteDeleteImpact) => {
    const line = overview?.lines.find((l) => l.profile.id === route.profile_id);
    if (route.becomes_empty || !line) return route.becomes_empty;
    return !line.members.some(
      (member) =>
        member.provider_id !== providerId &&
        !UNUSABLE_STATES.includes(member.state)
    );
  };
  const effectOf = (route: RouteDeleteImpact) => {
    if (isLeftEmpty(route)) return "prov.disable_empties";
    return route.is_primary ? "prov.disable_primary" : "prov.disable_backup";
  };
  return (
    <div className="flex flex-col gap-2">
      <p>{t("prov.disable_body")}</p>
      <ul className="flex flex-col gap-1">
        {inUse.map((route) => (
          <li key={route.profile_id}>
            <span className="font-semibold text-text-primary">
              {lineName(route.input_protocol)}
            </span>{" "}
            <span className={isLeftEmpty(route) ? "text-error" : undefined}>
              {t(effectOf(route))}
            </span>
          </li>
        ))}
      </ul>
    </div>
  );
}
