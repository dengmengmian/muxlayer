import { Trash2 } from "lucide-react";
import { Button, IconButton } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { ProviderSection, ReadRow } from "./DetailSection";
import { listedModels, type MappingRow } from "./model";
import type { ProviderDraftState } from "./useProviderDraft";

/// 编程工具常发的模型名，只作输入提示。
const CLIENT_MODELS = [
  "gpt-6.1-sol",
  "gpt-6-sol",
  "gpt-6-luna",
  "gpt-6-astra",
  "gpt-5.6",
  "gpt-5.6-sol",
  "gpt-5.6-terra",
  "gpt-5.6-luna",
  "gpt-5.5",
  "gpt-5.4",
  "gpt-5.4-mini",
  "gpt-5.3-codex",
  "gpt-5.2",
  "claude-opus-5-5",
  "claude-sonnet-5-5",
  "claude-fable-5-1",
  "claude-sonnet-4-7",
  "claude-sonnet-4-6",
  "claude-opus-4-8",
  "claude-opus-4-7",
  "claude-opus-4-6",
  "claude-haiku-4-5-20251001",
  "gemini-3.8-flash",
  "grok-4.7",
];

export function MappingSection({
  state,
  readOnly = false,
}: {
  state: ProviderDraftState;
  readOnly?: boolean;
}) {
  const { t } = useI18n();
  const { draft, errors, change } = state;
  const put = (index: number, patch: Partial<MappingRow>) =>
    change({
      mapping: draft.mapping.map((row, position) =>
        position === index ? { ...row, ...patch } : row
      ),
    });
  if (readOnly) {
    return (
      <ProviderSection title={t("prov.mapping")}>
        {draft.mapping.length === 0 && (
          <p className="pt-1 text-text-secondary">{t("prov.mapping_hint")}</p>
        )}
        {draft.mapping.map((row) => (
          <ReadRow key={`${row.from}-${row.to}`} label={row.from}>
            <span aria-hidden="true" className="text-text-muted">
              →
            </span>
            <code className="font-mono text-xs">{row.to}</code>
          </ReadRow>
        ))}
      </ProviderSection>
    );
  }
  return (
    <ProviderSection
      title={t("prov.mapping")}
      action={
        <Button
          onClick={() =>
            change({ mapping: [...draft.mapping, { from: "", to: "" }] })
          }
        >
          {t("prov.mapping_add")}
        </Button>
      }
    >
      <p className="text-xs text-text-secondary">{t("prov.mapping_hint")}</p>
      <datalist id="mapping-from">
        {CLIENT_MODELS.map((model) => (
          <option key={model} value={model} />
        ))}
      </datalist>
      <datalist id="mapping-to">
        {listedModels(draft).map((model) => (
          <option key={model} value={model} />
        ))}
      </datalist>
      {draft.mapping.map((row, index) => (
        <div key={index} className="flex items-center gap-2">
          <input
            className="form-input font-mono"
            list="mapping-from"
            aria-label={t("prov.mapping_from", { n: index + 1 })}
            placeholder={t("prov.mapping_from_placeholder")}
            value={row.from}
            onChange={(event) => put(index, { from: event.target.value })}
          />
          <span aria-hidden="true" className="text-text-muted">
            →
          </span>
          <input
            className="form-input font-mono"
            list="mapping-to"
            aria-label={t("prov.mapping_to", { n: index + 1 })}
            placeholder={t("prov.mapping_to_placeholder")}
            value={row.to}
            onChange={(event) => put(index, { to: event.target.value })}
          />
          <IconButton
            icon={Trash2}
            label={t("prov.mapping_remove", { n: index + 1 })}
            onClick={() =>
              change({
                mapping: draft.mapping.filter(
                  (_, position) => position !== index
                ),
              })
            }
          />
        </div>
      ))}
      {errors.mapping && (
        <p role="alert" className="text-xs text-error">
          {t(errors.mapping)}
        </p>
      )}
    </ProviderSection>
  );
}
