import { useEffect, useState } from "react";
import * as api from "@/lib/api";
import { Button, Dialog, LoadFailed, Loading, Tag } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type { InstructionsBackup } from "@/lib/bindings";
import { DiffView } from "./DiffView";

interface Change {
  scope: api.InstructionsScope;
  now: api.InstructionsStatus;
  next: string;
  outcome: "done" | { error: string } | null;
}

export function parseBackup(text: string): InstructionsBackup | null {
  try {
    const value = JSON.parse(text) as Partial<InstructionsBackup> | null;
    const isBackup =
      typeof value?.claude === "string" && typeof value.codex === "string";
    return isBackup ? (value as InstructionsBackup) : null;
  } catch {
    return null;
  }
}

/// 备份里是空的那一份不动：备份时文件不存在也会存成空，不能拿它清空现有内容。
async function planRestore(backup: InstructionsBackup): Promise<Change[]> {
  const wanted: [api.InstructionsScope, string][] = [
    ["claude_global", backup.claude],
    ["codex_global", backup.codex],
  ];
  const changes: Change[] = [];
  for (const [scope, next] of wanted) {
    if (!next) continue;
    const now = await api.readGlobalInstructions(scope);
    if (now.content !== next) changes.push({ scope, now, next, outcome: null });
  }
  return changes;
}

export function RestoreDialog({
  backup,
  onDone,
  onClose,
}: {
  backup: InstructionsBackup;
  onDone: () => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [changes, setChanges] = useState<Change[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let isCurrent = true;
    planRestore(backup)
      .then((value) => {
        if (!isCurrent) return;
        setChanges(value);
        setError(null);
      })
      .catch((reason: api.AppError) => {
        if (isCurrent) setError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, [backup, attempt]);

  const run = async () => {
    if (!changes || busy) return;
    setBusy(true);
    const done: Change[] = [];
    for (const change of changes) {
      const outcome = await api
        .writeGlobalInstructions(
          change.scope,
          change.next,
          change.now.fingerprint
        )
        .then(() => "done" as const)
        .catch((reason: api.AppError) => ({ error: reason.message }));
      done.push({ ...change, outcome });
    }
    setChanges(done);
    setBusy(false);
    onDone();
  };

  const isDone = changes?.some((change) => change.outcome !== null) ?? false;
  const canRun = !isDone && (changes?.length ?? 0) > 0;
  return (
    <Dialog
      open
      wide
      title={t("instr.restore_title")}
      onClose={onClose}
      locked={busy}
      footer={
        <>
          <Button onClick={onClose} disabled={busy} data-autofocus>
            {t(canRun ? "ui.cancel" : "ui.close")}
          </Button>
          {canRun && (
            <Button kind="primary" busy={busy} onClick={() => void run()}>
              {t("instr.restore_run")}
            </Button>
          )}
        </>
      }
    >
      {error && (
        <LoadFailed
          message={error}
          onRetry={() => setAttempt((value) => value + 1)}
        />
      )}
      {!changes && !error && <Loading />}
      {changes && (
        <p className="text-text-secondary">
          {t(
            changes.length === 0 ? "instr.restore_same" : "instr.restore_body"
          )}
        </p>
      )}
      {changes?.map(({ scope, now, next, outcome }) => (
        <section key={scope} className="flex flex-col gap-1.5">
          <div className="flex items-center gap-2">
            <h3 className="font-semibold">{t(`instr.scope.${scope}`)}</h3>
            <code className="min-w-0 flex-1 truncate text-xs">{now.path}</code>
            {outcome === "done" && (
              <Tag tone="live">{t("instr.restore_done")}</Tag>
            )}
          </div>
          {outcome !== null && outcome !== "done" && (
            <p role="alert" className="text-error">
              {t("instr.restore_failed", { error: outcome.error })}
            </p>
          )}
          {outcome === null && <DiffView before={now.content} after={next} />}
        </section>
      ))}
    </Dialog>
  );
}
