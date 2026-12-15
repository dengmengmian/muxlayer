import { useEffect, useState } from "react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import { Button, Dialog, Notice, Tag } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useClients } from "@/store/clients";
import type {
  ClientChangePreview,
  ClientChangeRequest,
  FileChangePreview,
} from "@/lib/bindings";

/// 改客户端配置前先给用户看清楚：改哪个文件、哪几项、从什么变成什么。
/// 确认时带回指纹，期间文件被别的程序改过就重新对比，不覆盖。
export function ClientChangeDialog({
  request,
  name,
  onClose,
  onDone,
}: {
  request: ClientChangeRequest;
  name: string;
  onClose: () => void;
  onDone: () => void;
}) {
  const { t } = useI18n();
  const refresh = useClients((s) => s.refresh);
  const [preview, setPreview] = useState<ClientChangePreview | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [isStale, setStale] = useState(false);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let isCurrent = true;
    api
      .previewClientChange(request)
      .then((value) => isCurrent && setPreview(value))
      .catch((reason: api.AppError) => {
        if (isCurrent) setError(reason.message);
      });
    return () => {
      isCurrent = false;
    };
  }, [request]);

  const undo = async (historyId: string) => {
    try {
      const back: ClientChangeRequest = {
        kind: "restore",
        history_id: historyId,
      };
      const { fingerprint } = await api.previewClientChange(back);
      await api.executeClientChange(back, fingerprint);
      toast("success", t("client.change_undone"));
    } catch (reason) {
      toast("error", (reason as api.AppError).message);
    }
    await refresh();
  };

  const run = async () => {
    if (!preview || busy) return;
    setBusy(true);
    setError(null);
    try {
      const result = await api.executeClientChange(
        request,
        preview.fingerprint
      );
      const undoId = result.undo_history_id;
      toast("success", t("client.change_done", { name }), {
        action: undoId
          ? { label: t("client.change_undo"), onClick: () => void undo(undoId) }
          : undefined,
      });
      await refresh();
      onDone();
    } catch (reason) {
      const latest = await api.previewClientChange(request).catch(() => null);
      const isChanged = latest && latest.fingerprint !== preview.fingerprint;
      if (isChanged) setPreview(latest);
      setStale(Boolean(isChanged));
      setError(isChanged ? null : (reason as api.AppError).message);
    } finally {
      setBusy(false);
    }
  };

  const files = preview?.files.filter((f) => f.operation !== "unchanged") ?? [];
  return (
    <Dialog
      open
      wide
      title={t(`client.change_title.${request.kind}`, { name })}
      onClose={onClose}
      locked={busy}
      footer={
        <>
          <Button onClick={onClose} disabled={busy} data-autofocus>
            {t(preview && !preview.has_changes ? "ui.close" : "ui.cancel")}
          </Button>
          {preview?.has_changes && (
            <Button kind="primary" busy={busy} onClick={() => void run()}>
              {t("client.change_run")}
            </Button>
          )}
        </>
      }
    >
      {!preview && !error && (
        <p role="status" className="text-text-secondary">
          {t("client.change_reading")}
        </p>
      )}
      {isStale && <Notice tone="warn">{t("client.change_stale")}</Notice>}
      {preview && (
        <p className="text-text-secondary">
          {t(preview.has_changes ? "client.change_body" : "client.change_none")}
        </p>
      )}
      {preview?.warnings.map((warning) => (
        <Notice key={warning} tone="warn">
          {warning}
        </Notice>
      ))}
      {files.map((file) => (
        <FileChange key={file.path} file={file} />
      ))}
      {error && (
        <p role="alert" className="text-error">
          {error}
        </p>
      )}
    </Dialog>
  );
}

export function FileChange({ file }: { file: FileChangePreview }) {
  const { t } = useI18n();
  return (
    <section className="flex flex-col gap-1.5">
      <div className="flex items-center gap-2">
        <code className="min-w-0 flex-1 break-all text-xs">{file.path}</code>
        <Tag>{t(`client.op.${file.operation}`)}</Tag>
      </div>
      {file.replaces_whole_file ? (
        <p className="text-text-secondary">{t("client.change_whole")}</p>
      ) : (
        <dl className="max-h-56 overflow-auto rounded-md border border-border bg-card-secondary p-2.5 font-mono text-xs">
          {file.keys.map((key) => (
            <div key={key.key} className="py-1">
              <dt className="text-text-secondary">
                {key.key}
                {key.is_secret && ` (${t("client.change_secret")})`}
              </dt>
              <dd className="break-all">
                <del className="block no-underline opacity-70">
                  − {key.before ?? t("client.change_empty")}
                </del>
                <ins className="block no-underline">
                  + {key.after ?? t("client.change_empty")}
                </ins>
              </dd>
            </div>
          ))}
        </dl>
      )}
    </section>
  );
}
