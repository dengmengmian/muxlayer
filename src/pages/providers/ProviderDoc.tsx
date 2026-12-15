import { useState } from "react";
import { MoreHorizontal } from "lucide-react";
import { useNavigate } from "react-router-dom";
import * as api from "@/lib/api";
import {
  Button,
  IconButton,
  Menu,
  MenuDivider,
  MenuItem,
  Notice,
  PageHead,
  Tag,
  UnsavedGuard,
  useConfirm,
} from "@/components/ui";
import { useLineText } from "@/pages/lines/useLineText";
import { useI18n } from "@/lib/i18n";
import { useClock } from "@/lib/useClock";
import { useLines } from "@/store/lines";
import { useProviders } from "@/store/global";
import type {
  MemberState,
  ProviderDeleteImpact,
  ProviderView,
  RouteDeleteImpact,
} from "@/lib/bindings";
import { AdvancedSection } from "./AdvancedSection";
import { ConnectionSection } from "./ConnectionSection";
import { DeleteProviderDialog } from "./DeleteProviderDialog";
import { HealthSection } from "./HealthSection";
import { LinesSection } from "./LinesSection";
import { MappingSection } from "./MappingSection";
import { ModelsSection } from "./ModelsSection";
import { TestResult } from "./TestResult";
import { AVAILABILITY_TONE } from "./model";
import type { ConnectionTest } from "./useConnectionTests";
import {
  replaceProvider,
  useProviderDraft,
  type ProviderDraftState,
} from "./useProviderDraft";

const WATCHED_PARAMS = ["id"];

export function ProviderDoc({
  provider,
  test,
  onTest,
  onForgetTest,
  onDeleted,
}: {
  provider: ProviderView;
  test: ConnectionTest | null;
  onTest: () => void;
  onForgetTest: () => void;
  onDeleted: () => void;
}) {
  const { t } = useI18n();
  const state = useProviderDraft(provider);
  const { isDirty, isSaving, unreadable } = state;
  const [isDeleting, setDeleting] = useState(false);

  const save = async () => {
    const isSaved = await state.save();
    // 测的是改之前的配置，留着会误导。
    if (isSaved) onForgetTest();
    return isSaved;
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <UnsavedGuard dirty={isDirty && !isSaving} params={WATCHED_PARAMS} />
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="max-w-[768px]">
          <PageHead
            title={provider.name}
            subtitle={<Availability provider={provider} />}
            actions={
              <>
                <Button
                  busy={test?.isRunning}
                  disabled={isDirty || !provider.enabled}
                  title={isDirty ? t("prov.save_first") : undefined}
                  onClick={onTest}
                >
                  {t("prov.test")}
                </Button>
                <ProviderMenu
                  provider={provider}
                  isDirty={isDirty}
                  onDelete={() => setDeleting(true)}
                />
              </>
            }
          />
          <div className="flex flex-col px-1">
            <div className="flex flex-col gap-2 px-5 pb-3 empty:hidden">
              {test && <TestResult test={test} onClose={onForgetTest} />}
              {unreadable.length > 0 && (
                <Notice tone="warn">
                  {t("prov.unreadable", {
                    what: unreadable
                      .map((field) => t(`prov.field.${field}`))
                      .join(t("prov.list_join")),
                  })}
                </Notice>
              )}
            </div>
            <LinesSection provider={provider} />
            <fieldset disabled={isSaving} className="contents">
              <ConnectionSection provider={provider} state={state} />
              <ModelsSection provider={provider} state={state} />
              <MappingSection state={state} />
            </fieldset>
            <HealthSection provider={provider} />
            <fieldset disabled={isSaving} className="contents">
              <AdvancedSection provider={provider} state={state} />
            </fieldset>
          </div>
        </div>
      </div>
      {isDirty && (
        <SaveBar
          state={state}
          onSave={() => void save()}
          onSaveAndTest={() =>
            void save().then((isSaved) => {
              if (isSaved) onTest();
            })
          }
          canTest={provider.enabled}
        />
      )}
      {isDeleting && (
        <DeleteProviderDialog
          provider={provider}
          onClose={() => setDeleting(false)}
          onDeleted={onDeleted}
        />
      )}
    </div>
  );
}

function Availability({ provider }: { provider: ProviderView }) {
  const now = useClock();
  const { t } = useI18n();
  const { ago } = useLineText();
  const { availability, last_verified_at: at } = provider;
  return (
    <span className="flex flex-wrap items-center gap-2">
      <Tag tone={AVAILABILITY_TONE[availability]}>
        {t(`prov.avail.${availability}`)}
      </Tag>
      {at &&
        (availability === "verified" ||
          availability === "verification_failed") && (
          <span>{t("prov.tested_at", { time: ago(at, now) })}</span>
        )}
      {availability !== "verified" && (
        <span>{t(`prov.avail_note.${availability}`)}</span>
      )}
    </span>
  );
}

function SaveBar({
  state,
  onSave,
  onSaveAndTest,
  canTest,
}: {
  state: ProviderDraftState;
  onSave: () => void;
  onSaveAndTest: () => void;
  canTest: boolean;
}) {
  const { t } = useI18n();
  const hasErrors = Object.keys(state.errors).length > 0;
  return (
    <div
      role="region"
      aria-label={t("prov.unsaved")}
      className="flex flex-none flex-wrap items-center gap-2 border-t border-border px-5 py-2.5"
    >
      <span
        role={state.error ? "alert" : "status"}
        className={`min-w-0 flex-1 [overflow-wrap:anywhere] ${
          state.error || hasErrors ? "text-error" : "text-text-secondary"
        }`}
      >
        {state.error ?? t(hasErrors ? "prov.fix_errors" : "prov.unsaved")}
      </span>
      <Button disabled={state.isSaving} onClick={state.discard}>
        {t("prov.discard")}
      </Button>
      {canTest && (
        <Button disabled={hasErrors || state.isSaving} onClick={onSaveAndTest}>
          {t("prov.save_and_test")}
        </Button>
      )}
      <Button
        kind="primary"
        busy={state.isSaving}
        disabled={hasErrors}
        onClick={onSave}
      >
        {t("prov.save")}
      </Button>
    </div>
  );
}

function ProviderMenu({
  provider,
  isDirty,
  onDelete,
}: {
  provider: ProviderView;
  isDirty: boolean;
  onDelete: () => void;
}) {
  const { t } = useI18n();
  const navigate = useNavigate();
  const [ask, dialog] = useConfirm();
  const [error, setError] = useState<string | null>(null);

  const setEnabled = async (enabled: boolean) => {
    replaceProvider(await api.updateProvider(provider.id, { enabled }));
    void useLines.getState().refresh();
  };
  const guarded = async (run: () => Promise<void>) => {
    setError(null);
    try {
      await run();
    } catch (reason) {
      setError((reason as api.AppError).message);
    }
  };
  // 停用和删除影响的是同样的线路，用同一份影响清单。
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
      },
    });

  return (
    <>
      <Menu
        label={t("ui.more")}
        trigger={(props) => (
          <IconButton {...props} icon={MoreHorizontal} label={t("ui.more")} />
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
                onClick={pick(() =>
                  navigate(
                    `/requests?provider=${encodeURIComponent(provider.name)}`
                  )
                )}
              >
                {t("prov.view_requests")}
              </MenuItem>
              <MenuItem
                disabled={provider.is_active || !provider.enabled}
                onClick={pick(makeFallback)}
              >
                {t(
                  provider.is_active ? "prov.fallback_already" : "prov.fallback"
                )}
              </MenuItem>
              <MenuItem
                onClick={pick(
                  () =>
                    void (provider.enabled
                      ? disable()
                      : guarded(() => setEnabled(true)))
                )}
              >
                {t(provider.enabled ? "prov.disable_open" : "prov.enable")}
              </MenuItem>
              <MenuDivider />
              <MenuItem
                danger
                disabled={isDirty}
                title={isDirty ? t("prov.save_first") : undefined}
                onClick={pick(onDelete)}
              >
                {t("prov.delete_open")}
              </MenuItem>
            </>
          );
        }}
      </Menu>
      {error && (
        <p role="alert" className="w-full text-error">
          {error}
        </p>
      )}
      {dialog}
    </>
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
