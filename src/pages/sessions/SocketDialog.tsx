import { useState } from "react";
import * as api from "@/lib/api";
import { Button, Dialog, Field, Notice } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { controlErrorText } from "./model";

/// 用自定义路径启动的 CodeLeveler 自动找不到，在这里告诉 MuxLayer。
export function SocketDialog({
  initialWorkspace,
  onClose,
  onSaved,
}: {
  initialWorkspace: string;
  onClose: () => void;
  onSaved: () => void;
}) {
  const { t } = useI18n();
  const [socket, setSocket] = useState("");
  const [workspace, setWorkspace] = useState(initialWorkspace);
  const [isBusy, setBusy] = useState(false);
  const [error, setError] = useState<api.AppError | null>(null);
  const [isOnline, setOnline] = useState<boolean | null>(null);

  const save = async () => {
    if (isBusy || !socket.trim()) return;
    setBusy(true);
    setError(null);
    setOnline(null);
    try {
      const probe = await api.sessionLevelerAddSocket(
        socket.trim(),
        workspace.trim()
      );
      setOnline(probe.online);
      onSaved();
    } catch (reason) {
      setError(reason as api.AppError);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open
      title={t("sess.socket.title")}
      onClose={onClose}
      locked={isBusy}
      footer={
        <>
          <Button onClick={onClose} disabled={isBusy}>
            {t("ui.close")}
          </Button>
          <Button
            kind="primary"
            busy={isBusy}
            disabled={!socket.trim()}
            onClick={() => void save()}
          >
            {t("sess.socket.save")}
          </Button>
        </>
      }
    >
      <p className="text-text-secondary">{t("sess.socket.body")}</p>
      <Field label={t("sess.socket.path")}>
        {({ id }) => (
          <input
            id={id}
            className="form-input"
            spellCheck={false}
            value={socket}
            onChange={(event) => setSocket(event.target.value)}
          />
        )}
      </Field>
      <Field label={t("sess.create.workspace")}>
        {({ id }) => (
          <input
            id={id}
            className="form-input"
            spellCheck={false}
            value={workspace}
            onChange={(event) => setWorkspace(event.target.value)}
          />
        )}
      </Field>
      {isOnline !== null && (
        <Notice tone={isOnline ? "live" : "warn"}>
          {t(isOnline ? "sess.socket.saved" : "sess.socket.saved_offline")}
        </Notice>
      )}
      {error && <Notice tone="bad">{controlErrorText(error, t)}</Notice>}
    </Dialog>
  );
}
