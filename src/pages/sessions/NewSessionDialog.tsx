import { useId, useRef, useState } from "react";
import * as api from "@/lib/api";
import { Button, Dialog, Field, Notice, Segmented } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useSessionDrafts } from "@/store/sessionDrafts";
import type { LiveSessionView } from "@/lib/bindings";
import {
  controlErrorText,
  isDefinitelyNotExecuted,
  isOutcomeUnknown,
} from "./model";

const DRAFT_KEY = "new-session";
const MODES = ["chat", "plan", "goal"] as const;
type Mode = (typeof MODES)[number];

/// 新建会话。同一次新建只用一个编号：结果未知时再点是核对，不会建出第二个。
export function NewSessionDialog({
  projects,
  initialWorkspace,
  onClose,
  onCreated,
}: {
  projects: string[];
  initialWorkspace: string;
  onClose: () => void;
  onCreated: (view: LiveSessionView, instruction: string) => void;
}) {
  const { t } = useI18n();
  const listId = useId();
  const instructionId = useId();
  const [workspace, setWorkspace] = useState(initialWorkspace);
  const [mode, setMode] = useState<Mode>("chat");
  const instruction = useSessionDrafts((s) => s.drafts[DRAFT_KEY] ?? "");
  const setDraft = useSessionDrafts((s) => s.setDraft);
  const [isBusy, setBusy] = useState(false);
  const [error, setError] = useState<api.AppError | null>(null);
  const requestId = useRef("");
  const isUnknown = error !== null && isOutcomeUnknown(error);

  const create = async () => {
    if (isBusy || !workspace.trim()) return;
    const isFirstTry = requestId.current === "";
    if (isFirstTry) requestId.current = crypto.randomUUID();
    setBusy(true);
    setError(null);
    try {
      const view = await api.sessionLevelerCreate(
        workspace.trim(),
        instruction,
        mode,
        requestId.current
      );
      setDraft(DRAFT_KEY, "");
      onCreated(view, instruction.trim());
    } catch (reason) {
      const failure = reason as api.AppError;
      if (isFirstTry && isDefinitelyNotExecuted(failure)) {
        requestId.current = "";
      }
      setError(failure);
      setBusy(false);
    }
  };
  const startOver = () => {
    requestId.current = "";
    setError(null);
  };

  return (
    <Dialog
      open
      title={t("sess.new")}
      onClose={onClose}
      locked={isBusy}
      footer={
        <>
          <Button onClick={onClose} disabled={isBusy}>
            {t("ui.cancel")}
          </Button>
          {isUnknown && (
            <Button onClick={startOver} disabled={isBusy}>
              {t("sess.create.again")}
            </Button>
          )}
          <Button
            kind="primary"
            busy={isBusy}
            disabled={!workspace.trim()}
            onClick={() => void create()}
          >
            {t(isUnknown ? "sess.unknown.check" : "sess.create.submit")}
          </Button>
        </>
      }
    >
      <Field label={t("sess.create.workspace")}>
        {({ id }) => (
          <>
            <input
              id={id}
              className="form-input"
              list={listId}
              value={workspace}
              disabled={isUnknown}
              spellCheck={false}
              onChange={(event) => setWorkspace(event.target.value)}
            />
            <datalist id={listId}>
              {projects.map((path) => (
                <option key={path} value={path} />
              ))}
            </datalist>
          </>
        )}
      </Field>
      <div className="grid grid-cols-[116px_minmax(0,1fr)] items-center gap-x-3">
        <span className="text-text-secondary">{t("sess.create.mode")}</span>
        <div>
          <Segmented
            label={t("sess.create.mode")}
            value={mode}
            disabled={isUnknown}
            options={MODES.map(
              (value) => [value, t(`sess.create.mode.${value}`)] as const
            )}
            onChange={setMode}
          />
        </div>
      </div>
      <div className="flex flex-col gap-1.5">
        <label htmlFor={instructionId} className="text-text-secondary">
          {t("sess.create.instruction")}
        </label>
        <textarea
          id={instructionId}
          rows={4}
          className="form-input flex-none resize-none"
          placeholder={t("sess.create.placeholder")}
          value={instruction}
          disabled={isUnknown}
          onChange={(event) => setDraft(DRAFT_KEY, event.target.value)}
        />
      </div>
      <p className="text-xs text-text-muted">{t("sess.create.note")}</p>
      {error && (
        <Notice tone={isUnknown ? "warn" : "bad"}>
          {isUnknown ? t("sess.create.unknown") : controlErrorText(error, t)}
        </Notice>
      )}
    </Dialog>
  );
}
