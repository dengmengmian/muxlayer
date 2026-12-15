import { Button, Dialog, Notice } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type { SkillsImportResult } from "@/lib/bindings";

/// 恢复备份后逐个说清楚：哪些回来了，哪些被跳过、为什么。
export function SkillsResultDialog({
  result: { imported, skipped },
  sourceName,
  onClose,
}: {
  result: SkillsImportResult;
  sourceName: (source: string) => string;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const isEmpty = imported.length === 0 && skipped.length === 0;
  return (
    <Dialog
      open
      title={t("skills.result_title")}
      onClose={onClose}
      footer={
        <Button kind="primary" onClick={onClose} data-autofocus>
          {t("ui.close")}
        </Button>
      }
    >
      {isEmpty && <p>{t("skills.result_empty")}</p>}
      {imported.length === 0 && skipped.length > 0 && (
        <Notice tone="warn">{t("skills.result_none")}</Notice>
      )}
      {imported.length > 0 && (
        <section>
          <h3 className="mb-1 font-semibold">
            {t("skills.result_imported", { n: imported.length })}
          </h3>
          <ul>
            {imported.map((skill) => (
              <li key={`${skill.source}/${skill.id}`} className="flex gap-2">
                <span className="min-w-0 flex-1 [overflow-wrap:anywhere]">
                  {skill.name}
                </span>
                <span className="text-text-secondary">
                  {sourceName(skill.source)}
                </span>
              </li>
            ))}
          </ul>
        </section>
      )}
      {skipped.length > 0 && (
        <section>
          <h3 className="mb-1 font-semibold">
            {t("skills.result_skipped", { n: skipped.length })}
          </h3>
          <ul>
            {skipped.map((skill, index) => (
              <li
                key={`${skill.source}/${skill.name}/${index}`}
                className="py-1"
              >
                <span className="[overflow-wrap:anywhere]">
                  {skill.name} · {sourceName(skill.source)}
                </span>
                <span className="block text-xs text-text-secondary">
                  {t(`skills.skip.${skill.reason}`, {
                    error: skill.error ?? "",
                  })}
                </span>
              </li>
            ))}
          </ul>
        </section>
      )}
    </Dialog>
  );
}
