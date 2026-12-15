import { useState } from "react";
import { Plus, Trash2 } from "lucide-react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import { useCloseGuard } from "@/components/common/useCloseGuard";
import { Button, Dialog, IconButton } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import {
  memoryLabel,
  mergeMemory,
  visibleEntries,
  type MemoryEntry,
} from "@/pet/petMemory";

export type Memory = Record<string, string>;

export function parseMemory(raw: string): Memory {
  const value: unknown = JSON.parse(raw);
  const isRecord = value && typeof value === "object" && !Array.isArray(value);
  return isRecord ? (value as Memory) : {};
}

export function PetMemory({
  memory,
  onSaved,
  onClose,
}: {
  memory: Memory;
  onSaved: (memory: Memory) => void;
  onClose: () => void;
}) {
  const { t, locale } = useI18n();
  const [original] = useState<MemoryEntry[]>(() => visibleEntries(memory));
  const [draft, setDraft] = useState(original);
  const isDirty = JSON.stringify(draft) !== JSON.stringify(original);
  const [close, guard] = useCloseGuard(isDirty, onClose);
  const [isSaving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const update = (index: number, patch: Partial<MemoryEntry>) =>
    setDraft(
      draft.map((entry, i) => (i === index ? { ...entry, ...patch } : entry))
    );
  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      const next = mergeMemory(memory, draft);
      await api.savePetMemory(JSON.stringify(next));
      toast("success", t("memory.saved"));
      onSaved(next);
    } catch (reason) {
      setError((reason as api.AppError).message);
      setSaving(false);
    }
  };
  return (
    <Dialog
      open
      title={t("memory.title")}
      onClose={close}
      locked={isSaving}
      footer={
        <>
          <Button onClick={close} disabled={isSaving}>
            {t("ui.cancel")}
          </Button>
          <Button kind="primary" busy={isSaving} onClick={() => void save()}>
            {t("memory.save")}
          </Button>
        </>
      }
    >
      <p className="text-text-secondary">{t("memory.hint")}</p>
      {draft.length === 0 && <p>{t("memory.empty")}</p>}
      {draft.map((entry, index) => (
        <div key={index} className="flex items-center gap-2">
          <input
            aria-label={`${t("memory.key")} ${index + 1}`}
            placeholder={t("memory.key")}
            className="form-input !w-28 flex-none"
            list="pet-memory-keys"
            value={entry.key}
            onChange={(event) => update(index, { key: event.target.value })}
          />
          <input
            aria-label={`${t("memory.value")} ${index + 1}`}
            placeholder={memoryLabel(entry.key, locale) || t("memory.value")}
            className="form-input min-w-0 flex-1"
            value={entry.value}
            onChange={(event) => update(index, { value: event.target.value })}
          />
          <IconButton
            label={t("memory.remove", { n: index + 1 })}
            icon={Trash2}
            onClick={() => setDraft(draft.filter((_, i) => i !== index))}
          />
        </div>
      ))}
      <datalist id="pet-memory-keys">
        {["name", "topic"].map((key) => (
          <option key={key} value={key} label={memoryLabel(key, locale)} />
        ))}
      </datalist>
      <div>
        <Button onClick={() => setDraft([...draft, { key: "", value: "" }])}>
          <Plus className="h-3.5 w-3.5" />
          {t("memory.add")}
        </Button>
      </div>
      {error && (
        <p role="alert" className="text-error">
          {error}
        </p>
      )}
      {guard}
    </Dialog>
  );
}
