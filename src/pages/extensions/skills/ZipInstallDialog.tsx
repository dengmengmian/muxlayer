import { useState } from "react";
import * as api from "@/lib/api";
import { FileButton } from "@/components/common/FileButton";
import { toast } from "@/components/common/Toast";
import { Button, Dialog, Field, Notice } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type { Skill, SkillSource } from "@/lib/bindings";

export function ZipInstallDialog({
  sources,
  sourceName,
  onInstalled,
  onClose,
}: {
  sources: SkillSource[];
  sourceName: (source: string) => string;
  onInstalled: (skill: Skill) => Promise<void>;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [source, setSource] = useState(sources[0]?.source ?? "");
  const [file, setFile] = useState<File | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const install = async () => {
    if (!file || busy) return;
    setBusy(true);
    setError(null);
    try {
      const bytes = new Uint8Array(await file.arrayBuffer());
      const skill = await api.importSkillFromZip(source, Array.from(bytes));
      toast("success", t("skills.zip_done", { name: skill.name }));
      await onInstalled(skill);
    } catch (reason) {
      const { code, message } = reason as api.AppError;
      setError(code === "SKILL_EXISTS" ? t("skills.zip_exists") : message);
      setBusy(false);
    }
  };

  return (
    <Dialog
      open
      title={t("skills.zip_title")}
      onClose={onClose}
      locked={busy}
      footer={
        <>
          <Button onClick={onClose} disabled={busy}>
            {t("ui.cancel")}
          </Button>
          <Button
            kind="primary"
            busy={busy}
            disabled={!file}
            onClick={() => void install()}
          >
            {t("skills.zip_run")}
          </Button>
        </>
      }
    >
      <Field label={t("skills.zip_where")}>
        {({ id }) => (
          <select
            id={id}
            value={source}
            onChange={(event) => setSource(event.target.value)}
            className="form-input"
          >
            {sources.map((item) => (
              <option key={item.source} value={item.source}>
                {sourceName(item.source)}
              </option>
            ))}
          </select>
        )}
      </Field>
      <div className="flex items-center gap-3">
        <FileButton
          label={t("skills.zip_choose")}
          accept=".zip,application/zip"
          onPick={(picked) => {
            setFile(picked);
            setError(null);
          }}
        />
        <span className="min-w-0 truncate text-text-secondary">
          {file?.name ?? t("skills.zip_none")}
        </span>
      </div>
      <Notice>{t("skills.zip_trust")}</Notice>
      {error && (
        <p role="alert" className="text-error">
          {error}
        </p>
      )}
    </Dialog>
  );
}
