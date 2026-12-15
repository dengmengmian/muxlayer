import { useCallback, useEffect, useState } from "react";
import { Trash2 } from "lucide-react";
import * as api from "@/lib/api";
import {
  Button,
  Dialog,
  IconButton,
  LoadFailed,
  Loading,
  useConfirm,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { ClientChangeDialog } from "@/pages/lines/ClientChangeDialog";
import type { ClientChangeRequest, HistoryEntry } from "@/lib/bindings";

const HISTORY_ID: Record<api.InstructionsScope, string> = {
  claude_global: "claude_instructions",
  codex_global: "codex_instructions",
};

export function HistoryDialog({
  scope,
  name,
  onRestored,
  onClose,
}: {
  scope: api.InstructionsScope;
  name: string;
  onRestored: () => void;
  onClose: () => void;
}) {
  const { t, locale } = useI18n();
  const [history, setHistory] = useState<HistoryEntry[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [restore, setRestore] = useState<ClientChangeRequest | null>(null);
  const [ask, confirmDialog] = useConfirm();

  const load = useCallback(async () => {
    try {
      setHistory(await api.listClientApplyHistory(HISTORY_ID[scope]));
      setError(null);
    } catch (reason) {
      setError((reason as api.AppError).message);
    }
  }, [scope]);
  useEffect(() => {
    void load();
  }, [load]);

  const timeText = (iso: string) =>
    new Date(iso).toLocaleString(locale === "zh" ? "zh-CN" : "en", {
      dateStyle: "medium",
      timeStyle: "short",
    });
  const askDelete = (item: HistoryEntry) =>
    ask({
      title: t("client.delete_backup_title", {
        time: timeText(item.created_at),
      }),
      body: t("client.delete_backup_body"),
      confirmLabel: t("client.delete"),
      danger: true,
      run: async () => {
        await api.deleteClientApplyHistory(item.id);
        await load();
      },
    });

  return (
    <Dialog open title={t("instr.history_title", { name })} onClose={onClose}>
      {error && (
        <LoadFailed
          title={t("instr.history_failed")}
          message={error}
          onRetry={() => void load()}
        />
      )}
      {!history && !error && <Loading />}
      {!error && history?.length === 0 && (
        <p className="text-text-secondary">{t("instr.history_none")}</p>
      )}
      {!error && history && history.length > 0 && (
        <ul>
          {history.map((item) => (
            <li
              key={item.id}
              className="flex items-center gap-2 border-t border-border py-1.5 first:border-t-0"
            >
              <span className="min-w-0 flex-1 tabular-nums">
                {timeText(item.created_at)}
                {item.is_initial && (
                  <span className="ml-2 text-xs text-text-secondary">
                    {t("instr.history_initial")}
                  </span>
                )}
              </span>
              <Button
                onClick={() =>
                  setRestore({ kind: "restore", history_id: item.id })
                }
              >
                {t("instr.history_restore")}
              </Button>
              <IconButton
                label={t("client.delete_backup")}
                icon={Trash2}
                onClick={() => askDelete(item)}
              />
            </li>
          ))}
        </ul>
      )}
      {restore && (
        <ClientChangeDialog
          request={restore}
          name={name}
          onClose={() => setRestore(null)}
          onDone={onRestored}
        />
      )}
      {confirmDialog}
    </Dialog>
  );
}
