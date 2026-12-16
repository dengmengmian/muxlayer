import { useRef, useState } from "react";
import { EllipsisVertical, History, Plus } from "lucide-react";
import { useSearchParams } from "react-router-dom";
import * as api from "@/lib/api";
import { MarkdownContent } from "@/components/common/MarkdownContent";
import { toast } from "@/components/common/Toast";
import {
  Button,
  Dialog,
  IconButton,
  LoadFailed,
  Loading,
  Menu,
  MenuDivider,
  MenuItem,
  Notice,
  Segmented,
  UnsavedGuard,
  useConfirm,
} from "@/components/ui";
import { fileStamp, useFiles } from "@/lib/files";
import { useI18n } from "@/lib/i18n";
import type { InstructionsBackup } from "@/lib/bindings";
import { DiffView } from "./extensions/instructions/DiffView";
import { HistoryDialog } from "./extensions/instructions/HistoryDialog";
import {
  parseBackup,
  RestoreDialog,
} from "./extensions/instructions/RestoreDialog";
import { TemplatesDialog } from "./extensions/instructions/TemplatesDialog";
import { useInstructionsFile } from "./extensions/instructions/useInstructionsFile";

const SCOPES = ["codex_global", "claude_global"] as const;
const WATCHED_PARAMS = ["scope"] as const;

export function Instructions() {
  const [params, setParams] = useSearchParams();
  const scope =
    SCOPES.find((key) => key === params.get("scope")) ?? "claude_global";
  return (
    <InstructionsEditor
      key={scope}
      scope={scope}
      onScope={(next) => setParams({ scope: next }, { replace: true })}
    />
  );
}

type OpenDialog =
  | { kind: "templates" | "history" | "conflict" }
  | { kind: "restore"; backup: InstructionsBackup };

function InstructionsEditor({
  scope,
  onScope,
}: {
  scope: api.InstructionsScope;
  onScope: (scope: api.InstructionsScope) => void;
}) {
  const { t } = useI18n();
  const files = useFiles();
  const file = useInstructionsFile(scope);
  const { base, draft, newer, isDirty, isSaving } = file;
  const [mode, setMode] = useState<"edit" | "preview">("edit");
  const [dialog, setDialog] = useState<OpenDialog | null>(null);
  const [ask, confirmDialog] = useConfirm();
  const backupInput = useRef<HTMLInputElement>(null);
  const name = t(`instr.scope.${scope}`);
  const closeDialog = () => setDialog(null);

  const afterDiscard = (run: () => void) => {
    if (!isDirty) return run();
    ask({
      title: t("ui.discard_title"),
      body: t("ui.discard_body"),
      confirmLabel: t("ui.discard"),
      danger: true,
      run,
    });
  };

  const save = async (over?: api.InstructionsStatus) => {
    try {
      const result = await file.save(over);
      if (result === "saved") {
        toast("success", t("instr.saved", { name }));
        closeDialog();
      }
      if (result === "conflict") setDialog({ kind: "conflict" });
    } catch (reason) {
      toast("error", (reason as api.AppError).message);
    }
  };

  const exportBoth = async () => {
    try {
      const backup = await api.exportInstructions();
      await files.save(
        `muxlayer-instructions-${fileStamp()}.json`,
        JSON.stringify(backup, null, 2)
      );
    } catch (reason) {
      toast("error", (reason as api.AppError).message);
    }
  };

  const openBackup = async (picked: File) => {
    const backup = parseBackup(await picked.text());
    if (!backup) return toast("error", t("instr.restore_bad"));
    setDialog({ kind: "restore", backup });
  };

  const openHistory = () =>
    afterDiscard(() => {
      if (!base) return;
      file.setDraft(base.content);
      setDialog({ kind: "history" });
    });

  const toolbar = (
    <div className="flex flex-wrap items-center gap-2">
      <Segmented
        label={t("instr.scope")}
        value={scope}
        options={SCOPES.map((key) => [key, t(`instr.scope.${key}`)] as const)}
        onChange={onScope}
      />
      {base && (
        <div className="ml-auto flex flex-wrap items-center justify-end gap-2">
          <Button onClick={openHistory}>
            <History className="h-4 w-4" aria-hidden="true" />
            {t("instr.history")}
          </Button>
          <Button onClick={() => setDialog({ kind: "templates" })}>
            <Plus className="h-4 w-4" aria-hidden="true" />
            {t("instr.templates")}
          </Button>
          <Menu
            label={t("instr.more")}
            trigger={(props) => (
              <IconButton
                {...props}
                label={t("instr.more")}
                icon={EllipsisVertical}
              />
            )}
          >
            {(close) => {
              const item = (label: string, run: () => void) => (
                <MenuItem
                  onClick={() => {
                    close();
                    run();
                  }}
                >
                  {label}
                </MenuItem>
              );
              return (
                <>
                  {item(t("instr.export"), () => void exportBoth())}
                  {item(t("instr.restore"), () =>
                    afterDiscard(() => {
                      file.setDraft(base.content);
                      backupInput.current?.click();
                    })
                  )}
                  {base.exists && (
                    <>
                      <MenuDivider />
                      {item(
                        t("instr.reveal"),
                        () => void files.reveal(base.path)
                      )}
                    </>
                  )}
                </>
              );
            }}
          </Menu>
        </div>
      )}
    </div>
  );

  if (!base) {
    return (
      <div className="flex min-w-0 flex-1 flex-col gap-3 px-8 pb-8 pt-4">
        {toolbar}
        {file.error ? (
          <LoadFailed
            title={t("instr.load_failed")}
            message={t("instr.load_failed_body", { error: file.error })}
            onRetry={() => void file.load()}
          />
        ) : (
          <Loading />
        )}
      </div>
    );
  }

  return (
    <div className="flex min-w-0 flex-1 flex-col gap-3 overflow-y-auto px-8 pb-8 pt-4">
      <UnsavedGuard dirty={isDirty} params={WATCHED_PARAMS} />
      {toolbar}
      {file.error && <Notice tone="bad">{file.error}</Notice>}
      {newer && (
        <Notice
          tone="warn"
          action={
            <Button onClick={() => setDialog({ kind: "conflict" })}>
              {t("instr.see_diff")}
            </Button>
          }
        >
          {t("instr.changed")}
        </Notice>
      )}
      <div className="flex items-center gap-3">
        <code className="min-w-0 flex-1 truncate text-xs" title={base.path}>
          {base.path}
        </code>
        <Segmented
          label={t("instr.view")}
          value={mode}
          options={[
            ["edit", t("instr.edit")],
            ["preview", t("instr.preview")],
          ]}
          onChange={setMode}
        />
      </div>
      {mode === "edit" ? (
        <div className="flex min-h-[260px] flex-1 flex-col">
          <label
            htmlFor="instructions-editor"
            className="mb-1.5 text-xs text-text-secondary"
          >
            {t("instr.markdown")}
          </label>
          <textarea
            id="instructions-editor"
            aria-label={t("instr.editor")}
            value={draft}
            onChange={(event) => file.setDraft(event.target.value)}
            placeholder={t("instr.placeholder")}
            disabled={isSaving}
            spellCheck={false}
            className="form-input min-h-[220px] flex-1 resize-none rounded-lg bg-card-secondary p-4 font-mono leading-relaxed"
          />
        </div>
      ) : (
        <div className="min-h-[220px] flex-1 overflow-y-auto rounded-lg p-4 shadow-hairline">
          {draft.trim() ? (
            <MarkdownContent content={draft} />
          ) : (
            <p className="text-text-muted">{t("instr.empty_preview")}</p>
          )}
        </div>
      )}
      <div className="flex items-center gap-2">
        <p role="status" className="flex-1 text-xs text-text-secondary">
          {[
            t("instr.size", { n: draft.length }),
            !base.exists && t("instr.missing"),
            isDirty
              ? t("instr.unsaved")
              : base.exists && t("instr.saved_state"),
          ]
            .filter(Boolean)
            .join(" · ")}
        </p>
        <Button
          disabled={isSaving}
          onClick={() => afterDiscard(() => file.adopt(newer ?? base))}
        >
          {t("instr.revert")}
        </Button>
        <Button
          kind="primary"
          disabled={!isDirty}
          busy={isSaving}
          onClick={() => void save()}
        >
          {t("instr.save")}
        </Button>
      </div>
      <input
        ref={backupInput}
        type="file"
        accept="application/json,.json"
        aria-label={t("instr.restore")}
        tabIndex={-1}
        className="hidden"
        onChange={(event) => {
          const picked = event.target.files?.[0];
          event.target.value = "";
          if (picked) void openBackup(picked);
        }}
      />

      <Dialog
        open={dialog?.kind === "conflict" && newer !== null}
        wide
        title={t("instr.conflict_title")}
        onClose={closeDialog}
        locked={isSaving}
        footer={
          <>
            <Button onClick={closeDialog} disabled={isSaving} data-autofocus>
              {t("instr.keep_editing")}
            </Button>
            <Button
              disabled={isSaving}
              onClick={() => {
                if (newer) file.adopt(newer);
                closeDialog();
              }}
            >
              {t("instr.keep_theirs")}
            </Button>
            <Button
              kind="danger-solid"
              busy={isSaving}
              onClick={() => newer && void save(newer)}
            >
              {t("instr.keep_mine")}
            </Button>
          </>
        }
      >
        <p className="text-text-secondary">{t("instr.conflict_body")}</p>
        {newer && <DiffView before={newer.content} after={draft} />}
      </Dialog>
      {dialog?.kind === "templates" && (
        <TemplatesDialog
          scope={scope}
          draft={draft}
          onUse={(next) => {
            file.setDraft(next);
            setMode("edit");
            closeDialog();
          }}
          onClose={closeDialog}
        />
      )}
      {dialog?.kind === "history" && (
        <HistoryDialog
          scope={scope}
          name={name}
          onRestored={() => {
            closeDialog();
            void file.load();
          }}
          onClose={closeDialog}
        />
      )}
      {dialog?.kind === "restore" && (
        <RestoreDialog
          backup={dialog.backup}
          onDone={() => void file.load()}
          onClose={closeDialog}
        />
      )}
      {confirmDialog}
    </div>
  );
}
