import { useEffect, useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import {
  AlertTriangle,
  CheckCircle2,
  ShieldAlert,
  XCircle,
} from "lucide-react";
import { Button, Dialog, Notice, Tag } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import {
  formatBytes,
  localizeBackendText,
  outcomeLabelKey,
  outcomeTone,
} from "@/lib/cleanupFormat";
import { useCleanup } from "@/store/cleanup";
import { cn } from "@/lib/utils";
import { ProgressBar } from "./Bits";

export function PlanDialog() {
  const { t, locale } = useI18n();
  const navigate = useNavigate();
  const open = useCleanup((s) => s.planDialogOpen);
  const plan = useCleanup((s) => s.plan);
  const executing = useCleanup((s) => s.executing);
  const executionLost = useCleanup((s) => s.executionLost);
  const progress = useCleanup((s) => s.progress);
  const result = useCleanup((s) => s.result);
  const planBusy = useCleanup((s) => s.planBusy);
  const planError = useCleanup((s) => s.planError);
  const confirmPlan = useCleanup((s) => s.confirmPlan);
  const closePlan = useCleanup((s) => s.closePlan);
  const cancelPlanExecution = useCleanup((s) => s.cancelPlanExecution);
  const pollPlanResult = useCleanup((s) => s.pollPlanResult);
  const startScan = useCleanup((s) => s.startScan);
  const [cancelRequested, setCancelRequested] = useState(false);
  const [acknowledged, setAcknowledged] = useState(false);
  const reasonText = (code: string | null, raw: string | null | undefined) => {
    if (code) {
      return t(
        `cleanup.reason.${code}`,
        localizeBackendText(raw ?? code, locale)
      );
    }
    return raw ? localizeBackendText(raw, locale) : "";
  };

  useEffect(() => {
    setCancelRequested(false);
    setAcknowledged(false);
  }, [plan?.id]);

  // Polling fallback for missed events; stops automatically once the result
  // lands or the store enters the terminal execution-lost state.
  useEffect(() => {
    if (!open || !executing || !plan || result || executionLost) return;
    let stopped = false;
    let timer: number | undefined;
    const tick = async () => {
      if (stopped) return;
      const res = await pollPlanResult(plan.id);
      if (stopped || res) return;
      const state = useCleanup.getState();
      if (!state.executing || state.executionLost || state.result) return;
      timer = window.setTimeout(tick, 450);
    };
    timer = window.setTimeout(tick, 450);
    return () => {
      stopped = true;
      if (timer !== undefined) window.clearTimeout(timer);
    };
  }, [open, executing, plan, result, executionLost, pollPlanResult]);

  const groupedItems = useMemo(() => {
    if (!plan) return [];
    const groups = new Map<
      string,
      { projectId: string; projectName: string; items: typeof plan.items }
    >();
    for (const item of plan.items) {
      const key = item.projectId || item.projectName;
      const group = groups.get(key) ?? {
        projectId: item.projectId,
        projectName: item.projectName,
        items: [],
      };
      group.items.push(item);
      groups.set(key, group);
    }
    return Array.from(groups.values());
  }, [plan]);
  const assetItems = plan?.assetItems ?? [];
  const worktreeItems = plan?.worktreeItems ?? [];
  const isPrunePlan = worktreeItems.some((w) => w.action === "prune");
  const isRemovePlan = worktreeItems.some((w) => w.action === "remove");
  const isWorktreePlan = worktreeItems.length > 0;
  const hasHighRisk = assetItems.some((a) => a.risk === "high") || isRemovePlan;
  const hasRecoveryAsset = assetItems.some(
    (a) => a.requiresReinstall || a.requiresRebuild || a.requiresNetwork
  );
  const hasReinstallAsset = assetItems.some((a) => a.requiresReinstall);
  const hasRebuildAsset = assetItems.some((a) => a.requiresRebuild);
  const hasNetworkAsset = assetItems.some((a) => a.requiresNetwork);
  const needsHighRiskAck =
    isWorktreePlan ||
    assetItems.some(
      (a) => a.risk === "high" || a.requiresReinstall || a.requiresNetwork
    );
  const hasMixedWorktreePlan =
    isWorktreePlan && (plan?.items.length ?? 0) + assetItems.length > 0;

  if (!plan) return null;

  const hasResult = Boolean(result);
  const isLost = !hasResult && !executing && executionLost;
  const title = hasResult
    ? t("cleanup.plan.title.result")
    : executing || planBusy
      ? t("cleanup.plan.title.running")
      : isLost
        ? t("cleanup.plan.title.lost")
        : t("cleanup.plan.title.confirm");

  const errorInfo = planError ? (
    <Notice tone="bad">
      {t(`cleanup.error.${planError.code}`, planError.message)}
    </Notice>
  ) : null;

  // ---- terminal state: polling failed or plan no longer exists ----
  if (isLost) {
    return (
      <Dialog
        open={open}
        title={title}
        onClose={closePlan}
        wide
        focusKey="lost"
        footer={
          <>
            <Button
              kind="default"
              onClick={() => {
                closePlan();
                navigate("/cleanup/history");
              }}
            >
              {t("cleanup.plan.view_history")}
            </Button>
            <Button
              kind="default"
              onClick={() => {
                useCleanup.setState({
                  executing: true,
                  executionLost: false,
                  planPollFailures: 0,
                  planError: null,
                });
                void pollPlanResult(plan.id);
              }}
            >
              {t("cleanup.r8.rec.retry")}
            </Button>
            <Button
              kind="default"
              onClick={() => {
                void startScan();
                closePlan();
              }}
            >
              {t("cleanup.plan.rescan")}
            </Button>
            <Button kind="primary" onClick={closePlan}>
              {t("cleanup.plan.close")}
            </Button>
          </>
        }
      >
        {errorInfo}
        <div
          role="status"
          aria-live="assertive"
          tabIndex={-1}
          data-autofocus
          className="rounded-lg border border-border bg-card-secondary p-3 text-sm"
        >
          {t("cleanup.plan.lost_desc")}
        </div>
      </Dialog>
    );
  }

  // ---- confirmed state ----
  if (!result && !executing) {
    const pureAssetPlan = plan.items.length === 0 && assetItems.length > 0;
    return (
      <Dialog
        open={open}
        title={title}
        onClose={closePlan}
        wide
        locked={planBusy}
        focusKey="confirm"
        footer={
          <>
            <Button
              kind="default"
              onClick={closePlan}
              disabled={planBusy}
              data-autofocus
            >
              {t("cleanup.plan.close")}
            </Button>
            <Button
              kind={isRemovePlan ? "danger" : "primary"}
              busy={planBusy}
              disabled={
                plan.items.length + assetItems.length + worktreeItems.length ===
                  0 ||
                (needsHighRiskAck && !acknowledged)
              }
              onClick={() => void confirmPlan()}
            >
              {isRemovePlan
                ? t("cleanup.plan.confirm.remove", { n: worktreeItems.length })
                : isPrunePlan
                  ? t("cleanup.plan.confirm.prune", { n: worktreeItems.length })
                  : t("cleanup.plan.confirm.clean", {
                      n: plan.items.length + assetItems.length,
                    })}
            </Button>
          </>
        }
      >
        {errorInfo}
        {hasMixedWorktreePlan && (
          <Notice tone="bad">{t("cleanup.error.MIXED_HIGH_RISK_PLAN")}</Notice>
        )}
        <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
          <div className="rounded-lg border border-border bg-card-secondary px-3 py-2">
            <div className="text-xs text-text-secondary">
              {t("cleanup.plan.size")}
            </div>
            <div className="text-base font-semibold tabular-nums">
              {formatBytes(plan.totals.freedBytes)}
            </div>
          </div>
          <div className="rounded-lg border border-border bg-card-secondary px-3 py-2">
            <div className="text-xs text-text-secondary">
              {t("cleanup.plan.type")}
            </div>
            <div className="text-sm">
              {isRemovePlan
                ? t("cleanup.plan.type.worktree_remove")
                : isPrunePlan
                  ? t("cleanup.plan.type.worktree_prune")
                  : assetItems.length > 0 &&
                      assetItems.every((a) => a.ecosystem === "rust")
                    ? plan.items.length > 0
                      ? t("cleanup.plan.type.rust_full")
                      : t("cleanup.plan.type.rust_profile")
                    : assetItems.length > 0 && plan.items.length === 0
                      ? t("cleanup.plan.type.ecosystem")
                      : plan.items.length > 0 && assetItems.length > 0
                        ? t("cleanup.plan.type.mixed")
                        : t("cleanup.plan.type.incremental")}
            </div>
          </div>
          <div className="rounded-lg border border-border bg-card-secondary px-3 py-2">
            <div className="text-xs text-text-secondary">
              {t("cleanup.plan.action")}
            </div>
            <div className="text-sm">
              {isRemovePlan
                ? t("cleanup.plan.action.remove_keep_branch")
                : isPrunePlan
                  ? t("cleanup.plan.action.prune_registration")
                  : hasRecoveryAsset
                    ? t("cleanup.plan.action.verified_delete")
                    : t("cleanup.plan.action.direct_delete")}
            </div>
          </div>
          <div className="rounded-lg border border-border bg-card-secondary px-3 py-2">
            <div className="text-xs text-text-secondary">
              {t("cleanup.plan.summary", {
                items: plan.totals.itemCount,
                bytes: formatBytes(plan.totals.freedBytes),
              })}
            </div>
            {!isWorktreePlan ? (
              <div className="mt-1 text-[11px] text-text-muted">
                {t("cleanup.r8.dev.afterCleanDesc")}
              </div>
            ) : null}
          </div>
        </div>
        <ul className="list-disc space-y-1 pl-5 text-xs text-text-secondary">
          {isWorktreePlan ? (
            <>
              <li>{t("cleanup.plan.warning_wt_remove")}</li>
              <li>{t("cleanup.plan.warning_wt_branch")}</li>
              <li>{t("cleanup.plan.warning_wt_other")}</li>
              <li>{t("cleanup.plan.warning_wt_revalidate")}</li>
            </>
          ) : (
            <>
              <li>{t("cleanup.plan.warning_irreversible")}</li>
              {(plan.items.length > 0 || hasRebuildAsset) && (
                <li>{t("cleanup.plan.warning_rebuild")}</li>
              )}
              {hasReinstallAsset && (
                <li>{t("cleanup.plan.warning_reinstall")}</li>
              )}
              {hasNetworkAsset && <li>{t("cleanup.plan.warning_network")}</li>}
              <li>
                {t(
                  pureAssetPlan
                    ? "cleanup.plan.warning_safe_assets"
                    : "cleanup.plan.warning_safe"
                )}
              </li>
              <li>{t("cleanup.plan.warning_estimate")}</li>
            </>
          )}
        </ul>
        {needsHighRiskAck && (
          <label className="flex cursor-pointer items-start gap-2 rounded-md border border-warning/40 bg-warning/5 p-2.5 text-xs">
            <input
              type="checkbox"
              checked={acknowledged}
              onChange={(e) => setAcknowledged(e.target.checked)}
              className="mt-0.5 size-4 flex-none accent-[var(--color-accent)]"
            />
            <span>
              {isRemovePlan
                ? t("cleanup.plan.ack.remove")
                : isPrunePlan
                  ? t("cleanup.plan.ack.prune")
                  : t("cleanup.plan.ack.high_risk")}
            </span>
          </label>
        )}
        {hasHighRisk && !isWorktreePlan && (
          <Notice tone="warn">{t("cleanup.plan.high_risk_note")}</Notice>
        )}
        {plan.skipped.length > 0 && (
          <Notice tone="warn">
            <div className="font-medium">
              {t("cleanup.plan.skipped_title", { n: plan.skipped.length })}
            </div>
            <div className="text-xs">{t("cleanup.plan.skipped_hint")}</div>
            <ul className="mt-2 space-y-1 text-xs">
              {plan.skipped.map((skip) => (
                <li key={skip.candidateId} className="[overflow-wrap:anywhere]">
                  <span className="font-medium">{skip.projectName}</span> ·{" "}
                  <span className="font-mono">{skip.path}</span> ·{" "}
                  {reasonText(skip.reasonCode, skip.reason)}
                </li>
              ))}
            </ul>
          </Notice>
        )}
        <div className="rounded-lg border border-border">
          <div className="border-b border-border bg-card-secondary px-3 py-1.5 text-xs font-medium text-text-secondary">
            {t("cleanup.plan.summary", {
              items: plan.totals.itemCount,
              bytes: formatBytes(plan.totals.freedBytes),
            })}
          </div>
          <div className="max-h-[260px] overflow-y-auto">
            {groupedItems.map((group) => (
              <div
                key={group.projectId}
                className="border-b border-border last:border-b-0"
              >
                <div className="flex items-center gap-2 px-3 py-1.5 text-xs font-medium">
                  <span>{group.projectName}</span>
                  <span className="text-text-muted">
                    {group.items.length} ·{" "}
                    {formatBytes(
                      group.items.reduce(
                        (sum, i) => sum + i.reclaimableBytes,
                        0
                      )
                    )}
                  </span>
                </div>
                <ul className="pb-1">
                  {group.items.map((item) => (
                    <li
                      key={item.candidateId}
                      className="flex items-start gap-2 px-3 py-1 text-xs"
                    >
                      <div className="min-w-0 flex-1">
                        <div className="break-all font-mono">
                          {item.unitPath}
                        </div>
                        <div className="text-text-muted">
                          {item.profileLabel} · {item.files} files ·{" "}
                          {formatBytes(item.allocatedBytes)}
                          {item.sharedHardlinkBytes > 0 &&
                            ` · ${t("cleanup.plan.planned_shared", {
                              bytes: formatBytes(item.sharedHardlinkBytes),
                            })}`}
                        </div>
                      </div>
                      <div className="flex-none tabular-nums">
                        {formatBytes(item.reclaimableBytes)}
                      </div>
                    </li>
                  ))}
                </ul>
              </div>
            ))}
            {assetItems.length > 0 && (
              <div className="border-t border-border">
                <div className="flex items-center gap-2 px-3 py-1.5 text-xs font-medium">
                  <span>
                    {t("cleanup.plan.assets_title", { n: assetItems.length })}
                  </span>
                  <span className="text-text-muted">
                    {formatBytes(
                      assetItems.reduce((sum, i) => sum + i.reclaimableBytes, 0)
                    )}
                  </span>
                </div>
                <ul className="pb-1">
                  {assetItems.map((item) => (
                    <li
                      key={item.candidateId}
                      className="flex items-start gap-2 px-3 py-1 text-xs"
                    >
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="font-medium">
                            {item.projectName} · {item.displayName}
                          </span>
                          <Tag
                            tone={
                              item.risk === "high"
                                ? "bad"
                                : item.risk === "medium"
                                  ? "wait"
                                  : "live"
                            }
                          >
                            {t(`cleanup.asset.risk.${item.risk}`)}
                          </Tag>
                          {item.requiresReinstall && (
                            <Tag tone="wait">
                              {t("cleanup.asset.reinstall")}
                            </Tag>
                          )}
                          {item.requiresRebuild && (
                            <Tag>{t("cleanup.asset.rebuild")}</Tag>
                          )}
                          {item.requiresNetwork && (
                            <Tag tone="warn">{t("cleanup.asset.network")}</Tag>
                          )}
                        </div>
                        <div className="break-all font-mono text-text-muted">
                          {item.path}
                        </div>
                        <div className="text-text-secondary">
                          {localizeBackendText(item.recovery, locale)}
                        </div>
                        {item.evidence.slice(0, 3).map((e, i) => (
                          <div key={i} className="text-text-muted">
                            {localizeBackendText(e, locale)}
                          </div>
                        ))}
                      </div>
                      <div className="flex-none tabular-nums">
                        {formatBytes(item.reclaimableBytes)}
                      </div>
                    </li>
                  ))}
                </ul>
              </div>
            )}
            {worktreeItems.length > 0 && (
              <div className="border-t border-border">
                <div className="flex items-center gap-2 px-3 py-1.5 text-xs font-medium">
                  <span>
                    {t("cleanup.plan.worktrees_title", {
                      n: worktreeItems.length,
                    })}
                  </span>
                  <span className="text-text-muted">
                    {formatBytes(
                      worktreeItems.reduce(
                        (sum, i) => sum + i.reclaimableBytes,
                        0
                      )
                    )}
                  </span>
                </div>
                <ul className="pb-1">
                  {worktreeItems.map((item) => (
                    <li
                      key={`${item.action}:${item.worktreeId}`}
                      className="flex items-start gap-2 px-3 py-1 text-xs"
                    >
                      <div className="min-w-0 flex-1">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="font-medium">
                            {item.repoName} · {item.name}
                          </span>
                          <Tag
                            tone={item.action === "remove" ? "warn" : "wait"}
                          >
                            {item.action === "remove"
                              ? t("cleanup.plan.wt_remove_tag")
                              : t("cleanup.plan.wt_prune_tag")}
                          </Tag>
                        </div>
                        <div className="break-all font-mono text-text-muted">
                          {item.path}
                        </div>
                        {item.action === "remove" && (
                          <>
                            <div className="text-text-secondary">
                              {t("cleanup.plan.wt_identity", {
                                branch: item.branch ?? "—",
                                head: (item.head ?? "—").slice(0, 12),
                                base: item.baseRef ?? "—",
                              })}
                            </div>
                            <div className="text-text-secondary">
                              {localizeBackendText(
                                item.integrationEvidence,
                                locale
                              )}
                            </div>
                            <div className="text-text-muted">
                              {item.branchPreserved
                                ? t("cleanup.plan.wt_branch_kept")
                                : t("cleanup.plan.wt_branch_unknown")}
                            </div>
                          </>
                        )}
                        {item.action === "prune" && (
                          <div className="text-text-secondary">
                            {t("cleanup.plan.wt_prune_desc")}
                          </div>
                        )}
                      </div>
                      <div className="flex-none tabular-nums">
                        {formatBytes(item.reclaimableBytes)}
                      </div>
                    </li>
                  ))}
                </ul>
              </div>
            )}
          </div>
        </div>
      </Dialog>
    );
  }

  // ---- running state ----
  if (executing && !result) {
    const done = progress?.doneItems ?? 0;
    const total = progress?.totalItems ?? plan.totals.itemCount;
    const percent = total > 0 ? (done / total) * 100 : null;
    return (
      <Dialog
        open={open}
        title={title}
        onClose={() => undefined}
        wide
        locked
        focusKey="running"
        footer={
          <>
            <Button
              kind="danger"
              disabled={cancelRequested}
              data-autofocus
              onClick={() => {
                setCancelRequested(true);
                void cancelPlanExecution();
              }}
            >
              {cancelRequested
                ? t("cleanup.plan.running_cancelling")
                : t("cleanup.plan.running_cancel")}
            </Button>
          </>
        }
      >
        {errorInfo}
        <div className="rounded-lg border border-border bg-card-secondary p-3">
          <ProgressBar
            value={percent}
            label={t("cleanup.plan.running_progress", { done, total })}
          />
          <div className="mt-2 flex items-center justify-between text-sm">
            <span className="font-medium">
              {t("cleanup.plan.running_progress", { done, total })}
            </span>
            <span className="tabular-nums text-text-secondary">
              {formatBytes(progress?.freedBytes ?? 0)}
            </span>
          </div>
          <div className="mt-1 text-xs text-text-secondary">
            {t("cleanup.plan.running_stats", {
              completed: progress?.completedItems ?? 0,
              skipped: progress?.skippedItems ?? 0,
              failed: progress?.failedItems ?? 0,
            })}
          </div>
          {progress?.currentProject && (
            <div className="mt-2 text-xs">
              {t("cleanup.plan.running_current", {
                name: progress.currentProject,
              })}
            </div>
          )}
          {progress?.currentPath && (
            <div className="mt-0.5 break-all font-mono text-[11px] text-text-muted">
              {t("cleanup.plan.running_current_path", {
                path: progress.currentPath,
              })}
            </div>
          )}
        </div>
        <p className="text-xs text-text-secondary">
          {t("cleanup.plan.warning_irreversible")}
        </p>
        {cancelRequested && (
          <Notice tone="warn">{t("cleanup.plan.running_cancelling")}</Notice>
        )}
      </Dialog>
    );
  }

  // ---- result state ----
  if (!result) return null;
  const totals = result.totals;
  const interrupted = totals.interrupted ?? 0;
  const allSkipped =
    !result.errorMessage &&
    totals.completed + totals.partiallyCompleted === 0 &&
    totals.skipped + totals.blocked > 0 &&
    totals.failed === 0 &&
    interrupted === 0 &&
    result.status !== "cancelled";
  const headline =
    result.status === "recovery_required"
      ? t("cleanup.plan.result.interrupted")
      : result.errorMessage
        ? t("cleanup.plan.result.failed")
        : result.status === "cancelled"
          ? t("cleanup.plan.result.cancelled")
          : result.status === "completed"
            ? t("cleanup.plan.result.completed")
            : allSkipped
              ? t("cleanup.plan.result.skipped_all")
              : result.status === "failed"
                ? t("cleanup.plan.result.failed")
                : t("cleanup.plan.result.partially");
  const headlineTone =
    result.status === "recovery_required"
      ? "text-warning"
      : result.errorMessage || result.status === "failed"
        ? "text-error"
        : result.status === "completed"
          ? "text-success"
          : "text-warning";
  const HeadIcon =
    result.status === "recovery_required"
      ? ShieldAlert
      : result.errorMessage || result.status === "failed"
        ? XCircle
        : result.status === "completed"
          ? CheckCircle2
          : result.status === "cancelled"
            ? ShieldAlert
            : AlertTriangle;
  const delta = totals.observedVolumeDeltaBytes;

  return (
    <Dialog
      open={open}
      title={title}
      onClose={closePlan}
      wide
      focusKey="result"
      footer={
        <>
          <Button
            kind="default"
            onClick={() => {
              closePlan();
              navigate("/cleanup/history");
            }}
          >
            {t("cleanup.plan.view_history")}
          </Button>
          <Button
            kind="default"
            onClick={() => {
              void startScan();
              closePlan();
            }}
          >
            {t("cleanup.plan.rescan")}
          </Button>
          <Button kind="primary" onClick={closePlan}>
            {t("cleanup.plan.close")}
          </Button>
        </>
      }
    >
      <div
        role="status"
        aria-live="polite"
        className="flex items-center gap-2 text-base font-semibold"
      >
        <HeadIcon
          className={cn("size-5 flex-none", headlineTone)}
          aria-hidden="true"
        />
        <span tabIndex={-1} data-autofocus className={headlineTone}>
          {headline}
        </span>
      </div>
      {result.errorMessage && (
        <Notice tone="bad">
          {localizeBackendText(result.errorMessage, locale)}
        </Notice>
      )}
      {result.historyError && (
        <Notice tone="warn">
          {localizeBackendText(result.historyError, locale)}
        </Notice>
      )}
      {result.status === "cancelled" && (
        <Notice tone="warn">{t("cleanup.plan.result.cancel_note")}</Notice>
      )}
      <div className="grid grid-cols-2 gap-2 sm:grid-cols-4">
        <div className="rounded-lg border border-border bg-card-secondary px-3 py-2">
          <div className="text-xs text-text-secondary">
            {t("cleanup.plan.result.deleted_items")}
          </div>
          <div className="text-base font-semibold tabular-nums">
            {totals.completed}
          </div>
          {totals.partiallyCompleted > 0 && (
            <div className="text-[11px] text-text-muted">
              {t("cleanup.plan.result.partial_note", {
                n: totals.partiallyCompleted,
              })}
            </div>
          )}
          {totals.cancelled > 0 && (
            <div className="text-[11px] text-text-muted">
              {t("cleanup.plan.result.cancelled_items", {
                n: totals.cancelled,
              })}
            </div>
          )}
        </div>
        <div className="rounded-lg border border-border bg-card-secondary px-3 py-2">
          <div className="text-xs text-text-secondary">
            {t("cleanup.plan.result.deleted_bytes")}
          </div>
          <div className="text-base font-semibold tabular-nums">
            {formatBytes(totals.freedBytes)}
          </div>
        </div>
        <div className="rounded-lg border border-border bg-card-secondary px-3 py-2">
          <div className="text-xs text-text-secondary">
            {t("cleanup.plan.result.volume_delta")}
          </div>
          <div className="text-base font-semibold tabular-nums">
            {delta === null
              ? "—"
              : `${delta >= 0 ? "+" : "−"}${formatBytes(Math.abs(delta))}`}
          </div>
        </div>
        <div className="rounded-lg border border-border bg-card-secondary px-3 py-2">
          <div className="text-xs text-text-secondary">
            {t("cleanup.plan.result.skipped", {
              n: totals.skipped + totals.blocked,
            })}{" "}
            · {t("cleanup.plan.result.failed_count", { n: totals.failed })}
          </div>
          <div className="text-base font-semibold tabular-nums">
            {totals.skipped + totals.blocked} / {totals.failed}
          </div>
          {interrupted > 0 && (
            <div className="text-[11px] text-warning">
              {t("cleanup.plan.result.interrupted_items", { n: interrupted })}
            </div>
          )}
        </div>
      </div>
      <p className="text-xs text-text-muted">
        {t("cleanup.plan.result.volume_note")}
      </p>
      {totals.sharedHardlinkBytes > 0 && (
        <Notice tone="neutral">
          {t("cleanup.plan.result.hardlink", {
            bytes: formatBytes(totals.sharedHardlinkBytes),
          })}
        </Notice>
      )}
      {result.outcomes.length > 0 && (
        <div className="rounded-lg border border-border">
          <div className="border-b border-border bg-card-secondary px-3 py-1.5 text-xs font-medium text-text-secondary">
            {t("cleanup.plan.result.reasons_title")}
          </div>
          <div className="max-h-[240px] overflow-y-auto">
            <table className="w-full border-collapse text-xs">
              <tbody>
                {result.outcomes.map((outcome) => (
                  <tr
                    key={outcome.candidateId}
                    className="border-b border-border last:border-b-0"
                  >
                    <td className="px-3 py-1.5 align-top">
                      <Tag tone={outcomeTone(outcome.status)}>
                        {t(outcomeLabelKey(outcome.status))}
                      </Tag>
                    </td>
                    <td className="px-2 py-1.5 align-top font-medium">
                      {outcome.projectName}
                      <div className="break-all font-mono font-normal text-text-muted">
                        {outcome.unitPath}
                      </div>
                      {(outcome.reason || outcome.reasonCode) && (
                        <div className="text-text-secondary">
                          {reasonText(outcome.reasonCode, outcome.reason)}
                        </div>
                      )}
                    </td>
                    <td className="whitespace-nowrap px-3 py-1.5 text-right align-top tabular-nums">
                      {formatBytes(outcome.freedBytes)}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </div>
      )}
      {plan.skipped.length > 0 && (
        <div className="text-xs text-text-secondary">
          {t("cleanup.plan.skipped_title", { n: plan.skipped.length })} ·{" "}
          {t("cleanup.plan.skipped_hint")}
        </div>
      )}
    </Dialog>
  );
}
