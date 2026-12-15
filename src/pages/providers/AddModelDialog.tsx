import { useState } from "react";
import { Button, Dialog, Field } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { listedModels } from "./model";
import type { ProviderDraftState } from "./useProviderDraft";

export function AddModelDialog({
  state,
  onClose,
}: {
  state: ProviderDraftState;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [value, setValue] = useState("");
  const name = value.trim();
  const isDuplicate = listedModels(state.draft).includes(name);
  const add = () => {
    if (!name || isDuplicate) return;
    state.change({ models: [...state.draft.models, name] });
    onClose();
  };
  return (
    <Dialog
      open
      title={t("prov.models_add")}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>{t("ui.cancel")}</Button>
          <Button kind="primary" disabled={!name || isDuplicate} onClick={add}>
            {t("prov.models_add_confirm")}
          </Button>
        </>
      }
    >
      <Field
        label={t("prov.model_id")}
        hint={t("prov.model_id_hint")}
        error={isDuplicate ? t("prov.model_exists") : null}
      >
        {({ id, describedBy }) => (
          <input
            id={id}
            aria-describedby={describedBy}
            className="form-input font-mono"
            data-autofocus
            value={value}
            onChange={(event) => setValue(event.target.value)}
            onKeyDown={(event) => event.key === "Enter" && add()}
          />
        )}
      </Field>
    </Dialog>
  );
}
