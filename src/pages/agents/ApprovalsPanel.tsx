import { useCallback, useEffect, useState } from "react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import { Button, Dot } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { usePolling } from "@/lib/usePolling";
import { formatTimestamp } from "@/lib/utils";
import type { ApprovalRequestRecord } from "@/lib/bindings";
import { agentErrorText } from "./model";

const REFRESH_MS = 3000;

function approvalStatus(approval: ApprovalRequestRecord) {
  return approval.status ?? "pending";
}

/// 一张审批卡片：谁、替谁、在哪个工作区、要做什么、风险、可选决定。
export function ApprovalCard({
  approval,
  onResponded,
}: {
  approval: ApprovalRequestRecord;
  onResponded?: () => void;
}) {
  const { t, locale } = useI18n();
  const [busy, setBusy] = useState(false);
  const status = approvalStatus(approval);
  const pending = status === "pending";
  const tone = pending
    ? "warn"
    : status === "denied" || status === "cancelled" || status === "expired"
      ? "bad"
      : "live";

  const respond = async (decision: string) => {
    setBusy(true);
    try {
      await api.respondAgentGatewayApproval(approval.approval_id, decision);
      toast("success", t("agents.approvals.responded"));
      onResponded?.();
    } catch (reason) {
      toast("error", agentErrorText(reason as api.AppError, t));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex flex-col gap-1.5 rounded-md border border-border p-3">
      <div className="flex flex-wrap items-center gap-2">
        <Dot tone={tone} />
        <span className="font-medium text-text-primary">
          {approval.agent_id}
        </span>
        <code className="rounded bg-input px-1.5 py-0.5 font-mono text-[11px]">
          {t(
            `agents.approval_operation.${approval.operation}`,
            approval.operation
          )}
        </code>
        <span className="text-xs text-text-secondary">
          {t(`agents.risk.${approval.risk_level}`, approval.risk_level)}
        </span>
        <span className="ml-auto text-xs text-text-muted">
          {t(`agents.approval_status.${status}`, status)}
        </span>
      </div>
      {approval.requested_scope && (
        <code className="min-w-0 whitespace-pre-wrap font-mono text-xs [overflow-wrap:anywhere]">
          {approval.requested_scope}
        </code>
      )}
      {approval.description &&
        approval.description !== approval.requested_scope && (
          <p className="text-sm text-text-secondary [overflow-wrap:anywhere]">
            {approval.description}
          </p>
        )}
      {(approval.file_targets ?? []).length > 0 && (
        <p className="min-w-0 font-mono text-xs text-text-secondary [overflow-wrap:anywhere]">
          {approval.file_targets?.join(", ")}
        </p>
      )}
      <p className="text-xs text-text-muted">
        task {approval.task_id.slice(0, 8)}
        {approval.parent_task_id
          ? ` · caller ${approval.parent_task_id.slice(0, 8)}`
          : ""}
        {approval.workspace_id ? ` · ${approval.workspace_id}` : ""} ·{" "}
        {formatTimestamp(approval.created_at, locale)}
      </p>
      {pending && (
        <div className="flex flex-wrap gap-2 pt-1">
          <Button
            kind="primary"
            busy={busy}
            onClick={() => void respond("allow_once")}
          >
            {t("agents.approvals.allow_once")}
          </Button>
          <Button busy={busy} onClick={() => void respond("allow_within_task")}>
            {t("agents.approvals.allow_within_task")}
          </Button>
          <Button busy={busy} onClick={() => void respond("deny")}>
            {t("agents.approvals.deny")}
          </Button>
          <Button
            kind="danger"
            busy={busy}
            onClick={() => void respond("cancel_task")}
          >
            {t("agents.approvals.cancel_task")}
          </Button>
        </div>
      )}
    </div>
  );
}

/// Desktop 审批中心：全局轮询待审批请求，并在同一处处理历史。
export function ApprovalsPanel() {
  const { t } = useI18n();
  const [approvals, setApprovals] = useState<ApprovalRequestRecord[] | null>(
    null
  );
  const load = useCallback(async () => {
    try {
      setApprovals(await api.listAgentGatewayApprovals(null, null));
    } catch {
      setApprovals([]);
    }
  }, []);
  useEffect(() => void load(), [load]);
  usePolling(() => void load(), REFRESH_MS);

  const list = approvals ?? [];
  const pending = list.filter((item) => approvalStatus(item) === "pending");
  const history = list
    .filter((item) => approvalStatus(item) !== "pending")
    .slice(0, 5);

  return (
    <section
      aria-label={t("agents.approvals.title")}
      className="mt-6 border-t border-border py-4"
    >
      <div className="flex items-center gap-2 pb-2">
        <h2 className="flex-1 text-base font-semibold tracking-[-0.02em]">
          {t("agents.approvals.title")}
        </h2>
        {pending.length > 0 && (
          <span className="rounded-full bg-warn/15 px-2 py-0.5 text-xs font-medium text-warn">
            {pending.length}
          </span>
        )}
      </div>
      {pending.length === 0 ? (
        <p className="py-1 text-text-muted">{t("agents.approvals.empty")}</p>
      ) : (
        <div className="flex flex-col gap-2">
          {pending.map((approval) => (
            <ApprovalCard
              key={approval.approval_id}
              approval={approval}
              onResponded={() => void load()}
            />
          ))}
        </div>
      )}
      {history.length > 0 && (
        <>
          <h3 className="pb-1 pt-3 text-xs font-medium text-text-secondary">
            {t("agents.approvals.history")}
          </h3>
          <div className="flex flex-col gap-2">
            {history.map((approval) => (
              <ApprovalCard key={approval.approval_id} approval={approval} />
            ))}
          </div>
        </>
      )}
    </section>
  );
}
