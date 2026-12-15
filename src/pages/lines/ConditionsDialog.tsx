import { useState } from "react";
import { Button, Dialog, Field, Notice } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type { RoutingConditions } from "@/types/route-profile";
import { useLineText } from "./useLineText";

const LONG_INPUT_CHARS = 100000;
/// 键是 Claude Code 等工具发后台小请求时用的模型名。
const QUICK: [key: string, patch: Partial<Draft>][] = [
  ["background", { model: "haiku" }],
  ["images", { images: "yes" }],
  ["long", { min: String(LONG_INPUT_CHARS) }],
  ["tools", { tools: "yes" }],
];

type Choice = "" | "yes" | "no";
interface Draft {
  model: string;
  images: Choice;
  tools: Choice;
  min: string;
  max: string;
  system: string;
  override: string;
}

const choiceOf = (value?: boolean | null): Choice =>
  value == null ? "" : value ? "yes" : "no";
const listOf = (text: string) =>
  text
    .split(/[,，]/)
    .map((part) => part.trim())
    .filter(Boolean);

function toDraft(c: RoutingConditions): Draft {
  return {
    model: c.model_name_match?.join(", ") ?? "",
    images: choiceOf(c.has_images),
    tools: choiceOf(c.has_tools),
    min: c.min_input_chars?.toString() ?? "",
    max: c.max_input_chars?.toString() ?? "",
    system: c.system_keywords?.join(", ") ?? "",
    override: c.model_override ?? "",
  };
}

function toConditions(draft: Draft): RoutingConditions {
  const result: RoutingConditions = {};
  const models = listOf(draft.model);
  const keywords = listOf(draft.system);
  if (models.length > 0) result.model_name_match = models;
  if (draft.images) result.has_images = draft.images === "yes";
  if (draft.tools) result.has_tools = draft.tools === "yes";
  if (draft.min) result.min_input_chars = Number(draft.min);
  if (draft.max) result.max_input_chars = Number(draft.max);
  if (keywords.length > 0) result.system_keywords = keywords;
  if (draft.override.trim()) result.model_override = draft.override.trim();
  return result;
}

export function ConditionsDialog({
  target,
  busy = false,
  onSave,
  onClose,
}: {
  target: {
    providerName: string;
    current: RoutingConditions;
  };
  busy?: boolean;
  onSave: (conditions: RoutingConditions) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const { conditions: describe } = useLineText();
  const [draft, setDraft] = useState(() => toDraft(target.current));
  const set = (patch: Partial<Draft>) => setDraft({ ...draft, ...patch });
  const result = toConditions(draft);
  const isBadRange =
    draft.min !== "" &&
    draft.max !== "" &&
    Number(draft.min) > Number(draft.max);
  const summary = describe(JSON.stringify(result));

  const text = (key: "model" | "system" | "override", hint: string) => (
    <Field label={t(`cond.field.${key}`)} hint={hint}>
      {({ id, describedBy }) => (
        <input
          id={id}
          aria-describedby={describedBy}
          className="form-input min-w-0 flex-1"
          value={draft[key]}
          onChange={(event) => set({ [key]: event.target.value })}
        />
      )}
    </Field>
  );
  const choice = (key: "images" | "tools") => (
    <Field label={t(`cond.field.${key}`)}>
      {({ id }) => (
        <select
          id={id}
          className="form-input min-w-0 flex-1"
          value={draft[key]}
          onChange={(event) => set({ [key]: event.target.value as Choice })}
        >
          <option value="">{t("cond.any")}</option>
          <option value="yes">{t("cond.yes")}</option>
          <option value="no">{t("cond.no")}</option>
        </select>
      )}
    </Field>
  );
  const length = (key: "min" | "max", error?: string) => (
    <Field label={t(`cond.field.${key}`)} error={error}>
      {({ id, describedBy }) => (
        <input
          id={id}
          aria-describedby={describedBy}
          inputMode="numeric"
          className="form-input min-w-0 flex-1"
          value={draft[key]}
          onChange={(event) =>
            set({ [key]: event.target.value.replace(/\D/g, "") })
          }
        />
      )}
    </Field>
  );

  return (
    <Dialog
      open
      wide
      title={t("cond.title", { name: target.providerName })}
      onClose={onClose}
      locked={busy}
      footer={
        <>
          <Button
            kind="ghost"
            disabled={busy}
            onClick={() => onSave({})}
            className="mr-auto"
          >
            {t("cond.clear")}
          </Button>
          <Button disabled={busy} onClick={onClose}>
            {t("ui.cancel")}
          </Button>
          <Button
            kind="primary"
            busy={busy}
            disabled={isBadRange}
            onClick={() => onSave(result)}
          >
            {t("lines.plan_save")}
          </Button>
        </>
      }
    >
      <p className="text-text-secondary">{t("cond.body")}</p>
      <div
        className="flex flex-wrap gap-2"
        role="group"
        aria-label={t("cond.quick")}
      >
        {QUICK.map(([key, patch]) => (
          <Button key={key} onClick={() => set(patch)}>
            {t(`cond.quick.${key}`)}
          </Button>
        ))}
      </div>
      {text("model", t("cond.comma"))}
      {choice("images")}
      {choice("tools")}
      {length("min")}
      {length("max", isBadRange ? t("cond.bad_range") : undefined)}
      {text("system", t("cond.comma"))}
      {text("override", t("cond.override_hint"))}
      <Notice>
        {summary ? t("cond.result", { what: summary }) : t("cond.result_none")}
      </Notice>
    </Dialog>
  );
}
