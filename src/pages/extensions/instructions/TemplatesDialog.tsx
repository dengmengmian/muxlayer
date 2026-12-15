import { useEffect, useState } from "react";
import * as api from "@/lib/api";
import { MarkdownContent } from "@/components/common/MarkdownContent";
import { Button, Dialog, LoadFailed, Loading } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/// 和后端追加模板时用的分隔一致。
const SEPARATOR = "\n\n---\n\n";

export function appendTemplate(draft: string, template: string): string {
  return draft.trim() ? `${draft.trimEnd()}${SEPARATOR}${template}` : template;
}

export function TemplatesDialog({
  scope,
  draft,
  onUse,
  onClose,
}: {
  scope: api.InstructionsScope;
  draft: string;
  onUse: (draft: string) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [templates, setTemplates] = useState<api.InstructionsTemplate[] | null>(
    null
  );
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [selectedId, setSelectedId] = useState<string | null>(null);

  useEffect(() => {
    let isCurrent = true;
    const tool = scope === "claude_global" ? "claude" : "codex";
    api
      .listInstructionsTemplates()
      .then((all) => {
        if (!isCurrent) return;
        setTemplates(
          all.filter(
            ({ scopes }) => scopes.includes("all") || scopes.includes(tool)
          )
        );
        setError(null);
      })
      .catch((reason: api.AppError) => {
        if (isCurrent) setError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, [scope, attempt]);

  const selected =
    templates?.find((item) => item.id === selectedId) ?? templates?.[0];
  return (
    <Dialog
      open
      wide
      title={t("instr.template_title")}
      onClose={onClose}
      footer={
        selected && (
          <>
            <span className="mr-auto text-xs text-text-muted">
              {t("instr.template_note")}
            </span>
            {draft.trim() && (
              <Button onClick={() => onUse(selected.content)}>
                {t("instr.template_replace")}
              </Button>
            )}
            <Button
              kind="primary"
              onClick={() => onUse(appendTemplate(draft, selected.content))}
            >
              {t("instr.template_append")}
            </Button>
          </>
        )
      }
    >
      {error && (
        <LoadFailed
          message={error}
          onRetry={() => setAttempt((value) => value + 1)}
        />
      )}
      {!templates && !error && <Loading />}
      {templates?.length === 0 && <p>{t("instr.template_none")}</p>}
      {selected && (
        <div className="flex h-[46vh] min-h-0 gap-4">
          <ul
            aria-label={t("instr.template_list")}
            className="w-48 flex-none overflow-y-auto"
          >
            {templates?.map((item) => (
              <li key={item.id}>
                <button
                  type="button"
                  aria-pressed={item.id === selected.id}
                  onClick={() => setSelectedId(item.id)}
                  className={cn(
                    "flex w-full flex-col rounded-md px-2 py-1.5 text-left",
                    item.id === selected.id ? "bg-selected" : "hover:bg-hover"
                  )}
                >
                  {item.title}
                  <span className="text-xs text-text-secondary">
                    {t(`instr.category.${item.category}`, item.category)}
                  </span>
                </button>
              </li>
            ))}
          </ul>
          <div className="min-w-0 flex-1 overflow-y-auto rounded-md border border-border p-3">
            <p className="mb-2 text-text-secondary">{selected.description}</p>
            <MarkdownContent content={selected.content} />
          </div>
        </div>
      )}
    </Dialog>
  );
}
