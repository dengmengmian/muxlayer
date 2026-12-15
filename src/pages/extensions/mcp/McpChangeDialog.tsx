import { toast } from "@/components/common/Toast";
import { Button, Dialog, Notice, Tag } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { FileChange } from "@/pages/lines/ClientChangeDialog";
import type {
  ClientId,
  McpChangeRequest,
  McpNotice,
  McpTargetPreview,
} from "@/lib/bindings";
import { useMcpChange, type ChangeStep } from "./useMcpChange";

export interface McpChange {
  title: string;
  requests: McpChangeRequest[];
}

const isRunnable = ({ preview }: ChangeStep) =>
  preview.error === null && preview.changes.length > 0;

/// 所有 MCP 改动都经过这里：先看每个工具会改什么，写完逐个显示成败，可以撤销。
export function McpChangeDialog({
  change,
  clientName,
  onChanged,
  onClose,
}: {
  change: McpChange;
  clientName: (client: ClientId) => string;
  onChanged: () => Promise<void>;
  /// 参数表示这次改动有没有执行过；没执行就回到刚才的表单。
  onClose: (isDone: boolean) => void;
}) {
  const { t } = useI18n();
  const { steps, error, isStale, busy, undoIds, run, retryFailed, undo } =
    useMcpChange(change.requests, onChanged);

  const isDone = steps?.some((step) => step.outcome !== null) ?? false;
  const failures =
    steps?.filter((step) => step.outcome?.state === "failed").length ?? 0;
  const canRun = !isDone && (steps?.some(isRunnable) ?? false);

  const undoAll = async () => {
    const { failed, reason } = await undo();
    if (failed > 0) {
      toast(
        "error",
        t("mcp.change.undo_partial", { n: failed, error: reason })
      );
      return;
    }
    toast("success", t("mcp.change.undone"));
    onClose(false);
  };

  return (
    <Dialog
      open
      wide
      title={change.title}
      onClose={() => onClose(isDone)}
      locked={busy}
      footer={
        <>
          {undoIds.length > 0 && (
            <Button disabled={busy} onClick={() => void undoAll()}>
              {t("mcp.change.undo")}
            </Button>
          )}
          {isDone && failures > 0 && (
            <Button disabled={busy} onClick={retryFailed}>
              {t("mcp.change.retry")}
            </Button>
          )}
          <Button
            onClick={() => onClose(isDone)}
            disabled={busy}
            kind={isDone ? "primary" : "default"}
            data-autofocus
          >
            {t(canRun ? "ui.cancel" : "ui.close")}
          </Button>
          {canRun && (
            <Button kind="primary" busy={busy} onClick={() => void run()}>
              {t("mcp.change.run")}
            </Button>
          )}
        </>
      }
    >
      {!steps && !error && (
        <p role="status" className="text-text-secondary">
          {t("mcp.change.reading")}
        </p>
      )}
      {error && (
        <p role="alert" className="text-error">
          {error}
        </p>
      )}
      {isStale && <Notice tone="warn">{t("mcp.change.stale")}</Notice>}
      {steps && !isDone && (
        <p className="text-text-secondary">
          {t(canRun ? "mcp.change.body" : "mcp.change.none")}
        </p>
      )}
      {isDone && (
        <Notice tone={failures > 0 ? "warn" : "live"}>
          {failures > 0
            ? t("mcp.change.result_partial", {
                ok: (steps?.length ?? 0) - failures,
                failed: failures,
              })
            : t("mcp.change.result_ok")}
        </Notice>
      )}
      {steps?.map((step) => (
        <StepView
          key={`${step.requestIndex}-${step.preview.client}`}
          step={step}
          name={clientName(step.preview.client)}
        />
      ))}
    </Dialog>
  );
}

function StepView({ step, name }: { step: ChangeStep; name: string }) {
  const { t } = useI18n();
  const { preview, outcome } = step;
  return (
    <section aria-label={name} className="flex flex-col gap-1.5">
      <div className="flex items-center gap-2">
        <h3 className="flex-1 font-semibold">{name}</h3>
        <StepTag step={step} />
      </div>
      {outcome?.state === "failed" && (
        <p className="text-error [overflow-wrap:anywhere]">
          {outcome.error.code === "MCP_CONFIG_CHANGED"
            ? t("mcp.change.stale")
            : outcome.error.message}
        </p>
      )}
      {!outcome && <PreviewView preview={preview} name={name} />}
    </section>
  );
}

function StepTag({ step: { preview, outcome } }: { step: ChangeStep }) {
  const { t } = useI18n();
  if (outcome?.state === "written") {
    return <Tag tone="live">{t("mcp.change.ok")}</Tag>;
  }
  if (outcome?.state === "failed" || preview.error) {
    return <Tag tone="bad">{t("mcp.change.failed")}</Tag>;
  }
  return outcome || preview.changes.length === 0 ? (
    <Tag>{t("mcp.change.same")}</Tag>
  ) : null;
}

function PreviewView({
  preview,
  name,
}: {
  preview: McpTargetPreview;
  name: string;
}) {
  const { t } = useI18n();
  const noticeText = (notice: McpNotice) =>
    notice.kind === "field_not_copied"
      ? t("mcp.change.not_copied", { client: name, field: notice.field })
      : t("mcp.change.secret_missing", {
          server: notice.server,
          key: notice.key,
        });
  if (preview.error) {
    return (
      <p className="text-error [overflow-wrap:anywhere]">
        {preview.error.message}
      </p>
    );
  }
  return (
    <>
      {preview.changes.length > 0 && (
        <FileChange
          file={{
            name: preview.config_path,
            path: preview.config_path,
            operation: "modify",
            replaces_whole_file: false,
            keys: preview.changes,
          }}
        />
      )}
      {preview.notices.map((notice) => (
        <Notice key={JSON.stringify(notice)} tone="warn">
          {noticeText(notice)}
        </Notice>
      ))}
    </>
  );
}
