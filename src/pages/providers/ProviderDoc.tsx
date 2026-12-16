import { useState } from "react";
import { Pencil, Zap } from "lucide-react";
import {
  Button,
  Dot,
  Notice,
  Tag,
  TONE_TEXT,
  UnsavedGuard,
  useConfirm,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { tileInitial } from "@/lib/tiles";
import { useClock } from "@/lib/useClock";
import { useLineText } from "@/pages/lines/useLineText";
import type { ProviderView } from "@/lib/bindings";
import { AdvancedSection } from "./AdvancedSection";
import { ConnectionSection } from "./ConnectionSection";
import { ConnectionView } from "./ConnectionView";
import { HealthSection } from "./HealthSection";
import { MappingSection } from "./MappingSection";
import { ModelsSection } from "./ModelsSection";
import { TestResult } from "./TestResult";
import { AVAILABILITY_TONE, providerTone } from "./model";
import type { ConnectionTest } from "./useConnectionTests";
import { useProviderDraft, type ProviderDraftState } from "./useProviderDraft";

const WATCHED_PARAMS = ["id"];
const TABS = ["connection", "models", "requests"] as const;
type Tab = (typeof TABS)[number];

/// 默认只读；点「编辑」后同一页进入可编辑表单，保存或再点一次回到只读。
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
  const [isEditing, setEditing] = useState(false);
  const [tab, setTab] = useState<Tab>("connection");
  const [ask, confirmDialog] = useConfirm();

  const beginEdit = (after?: () => void) => {
    setEditing(true);
    after?.();
  };
  const toggleEdit = () => {
    if (!isEditing) {
      setEditing(true);
      return;
    }
    if (!isDirty) {
      setEditing(false);
      return;
    }
    ask({
      title: t("ui.discard_title"),
      body: t("ui.discard_body"),
      confirmLabel: t("ui.discard"),
      danger: true,
      run: () => {
        state.discard();
        setEditing(false);
      },
    });
  };
  const save = async () => {
    const isSaved = await state.save();
    if (isSaved) {
      onForgetTest();
      setEditing(false);
    }
    return isSaved;
  };
  const shownName = isEditing ? state.draft.name : provider.name;
  const shownUrl = isEditing ? state.draft.baseUrl : provider.base_url;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <UnsavedGuard dirty={isDirty && !isSaving} params={WATCHED_PARAMS} />
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="min-w-0 px-[34px] pb-10 pt-6 max-[1130px]:px-[22px]">
          <header className="flex flex-wrap items-start gap-3.5">
            <span
              aria-hidden="true"
              className={cn(
                "tile tile-lg mt-0.5",
                `tone-${providerTone(provider)}`
              )}
            >
              {tileInitial(provider.name)}
            </span>
            <div className="min-w-0 flex-1 basis-48">
              <h1 className="truncate text-[21px] font-semibold leading-tight tracking-[-0.02em]">
                {shownName}
              </h1>
              <div
                className="mt-0.5 truncate font-mono text-xs text-text-secondary"
                title={shownUrl}
              >
                {shownUrl}
              </div>
            </div>
            <div className="flex flex-none flex-wrap items-center gap-2">
              <Button
                onClick={toggleEdit}
                aria-pressed={isEditing}
                disabled={isSaving}
              >
                <Pencil aria-hidden="true" className="h-4 w-4" />
                {t(isEditing ? "prov.edit_done" : "prov.edit")}
              </Button>
              <Button
                kind="primary"
                busy={test?.isRunning}
                disabled={isDirty || !provider.enabled}
                title={isDirty ? t("prov.save_first") : undefined}
                onClick={onTest}
              >
                <Zap aria-hidden="true" className="h-4 w-4" />
                {t("prov.test")}
              </Button>
            </div>
          </header>

          <div className="mt-3 flex flex-wrap items-center gap-x-3 gap-y-2 text-xs">
            {provider.is_active && (
              <Tag tone="wait">{t("prov.global_default")}</Tag>
            )}
            <Availability provider={provider} />
          </div>

          <div className="mt-3 flex flex-col gap-2 empty:hidden">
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

          <div
            role="tablist"
            className="mt-3 flex flex-none gap-6 border-b border-border max-[1130px]:gap-4"
          >
            {TABS.map((key) => (
              <button
                key={key}
                type="button"
                role="tab"
                aria-selected={tab === key}
                onClick={() => setTab(key)}
                className={cn(
                  "flex h-[42px] flex-none items-center border-b-2 border-transparent px-0.5 text-sm text-text-secondary hover:text-text-primary",
                  tab === key && "border-accent font-semibold text-accent"
                )}
              >
                {t(`prov.tab.${key}`)}
              </button>
            ))}
          </div>

          <div className="flex min-w-0 flex-col pt-1">
            {tab === "connection" &&
              (isEditing ? (
                <fieldset disabled={isSaving} className="contents">
                  <ConnectionSection provider={provider} state={state} />
                  <AdvancedSection provider={provider} state={state} />
                </fieldset>
              ) : (
                <ConnectionView
                  provider={provider}
                  state={state}
                  onDeleted={onDeleted}
                />
              ))}
            {tab === "models" && (
              <fieldset disabled={isSaving} className="contents">
                <ModelsSection
                  provider={provider}
                  state={state}
                  editing={isEditing}
                  onEnterEdit={beginEdit}
                />
                <MappingSection state={state} readOnly={!isEditing} />
              </fieldset>
            )}
            {tab === "requests" && <HealthSection provider={provider} />}
          </div>
        </div>
      </div>
      {isEditing && isDirty && (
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
      {confirmDialog}
    </div>
  );
}

function Availability({ provider }: { provider: ProviderView }) {
  const now = useClock();
  const { t } = useI18n();
  const { ago } = useLineText();
  const { availability, last_verified_at: at } = provider;
  const tone = AVAILABILITY_TONE[availability];
  return (
    <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
      <span
        className={cn(
          "inline-flex items-center gap-1.5 font-medium",
          TONE_TEXT[tone]
        )}
      >
        <Dot tone={tone} />
        {t(`prov.avail.${availability}`)}
      </span>
      {at &&
        (availability === "verified" ||
          availability === "verification_failed") && (
          <span className="text-text-secondary">
            {t("prov.tested_at", { time: ago(at, now) })}
          </span>
        )}
      {availability !== "verified" && (
        <span className="text-text-secondary">
          {t(`prov.avail_note.${availability}`)}
        </span>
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
