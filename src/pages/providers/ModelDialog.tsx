import { useState } from "react";
import * as api from "@/lib/api";
import { Button, Dialog, Field } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { ALL_CAPABILITIES } from "@/types/provider";
import { catalogContextWindow } from "./model";
import type { ProviderDraftState } from "./useProviderDraft";

/// 一个模型的能力和上下文。只改表单，点页面下方的保存才写入。
export function ModelDialog({
  model,
  state,
  onClose,
}: {
  model: string;
  state: ProviderDraftState;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const { draft, update } = state;
  const [capabilities, setCapabilities] = useState(
    draft.capabilities[model] ?? []
  );
  const own = draft.contextWindows[model];
  const [windowText, setWindowText] = useState(own ? String(own) : "");
  const [isGuessing, setGuessing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const isWindowValid = /^([1-9]\d*)?$/.test(windowText.trim());

  const guess = async () => {
    setGuessing(true);
    setError(null);
    try {
      const seeded = await api.seedModelCapabilities(draft.type, [model]);
      setCapabilities(seeded[model] ?? []);
    } catch (reason) {
      setError((reason as api.AppError).message);
    } finally {
      setGuessing(false);
    }
  };
  const apply = () => {
    update((current) => {
      const contextWindows = { ...current.contextWindows };
      delete contextWindows[model];
      if (windowText.trim()) contextWindows[model] = Number(windowText);
      const all = { ...current.capabilities };
      delete all[model];
      if (capabilities.length > 0) all[model] = [...capabilities].sort();
      return { ...current, contextWindows, capabilities: all };
    });
    onClose();
  };
  return (
    <Dialog
      open
      title={model}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>{t("ui.cancel")}</Button>
          <Button kind="primary" disabled={!isWindowValid} onClick={apply}>
            {t("prov.apply")}
          </Button>
        </>
      }
    >
      <fieldset className="flex flex-col gap-2">
        <legend className="pb-1.5 text-text-secondary">
          {t("prov.capabilities")}
        </legend>
        <div className="grid grid-cols-2 gap-x-4 gap-y-1.5">
          {ALL_CAPABILITIES.map((capability) => (
            <label key={capability} className="flex items-center gap-2">
              <input
                type="checkbox"
                checked={capabilities.includes(capability)}
                onChange={(event) =>
                  setCapabilities(
                    event.target.checked
                      ? [...capabilities, capability]
                      : capabilities.filter((item) => item !== capability)
                  )
                }
              />
              {t(`prov.cap.${capability}`)}
            </label>
          ))}
        </div>
        <div className="flex items-center gap-2">
          <Button busy={isGuessing} onClick={() => void guess()}>
            {t("prov.capabilities_guess")}
          </Button>
          <span className="text-xs text-text-muted">
            {t("prov.capabilities_hint")}
          </span>
        </div>
        {error && (
          <p role="alert" className="text-xs text-error">
            {error}
          </p>
        )}
      </fieldset>
      <Field
        label={t("prov.context")}
        hint={t("prov.context_hint")}
        error={isWindowValid ? null : t("prov.error.positive")}
      >
        {({ id, describedBy }) => (
          <input
            id={id}
            aria-describedby={describedBy}
            aria-invalid={!isWindowValid}
            inputMode="numeric"
            className="form-input"
            value={windowText}
            placeholder={
              catalogContextWindow(draft.type, model)?.toString() ??
              t("prov.unknown")
            }
            onChange={(event) => setWindowText(event.target.value)}
          />
        )}
      </Field>
    </Dialog>
  );
}
