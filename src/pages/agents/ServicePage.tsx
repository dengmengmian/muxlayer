import { useEffect, useState } from "react";
import { Link } from "react-router-dom";
import {
  ArrowRight,
  Copy,
  Pencil,
  Play,
  RefreshCcw,
  Square,
} from "lucide-react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import {
  Button,
  Dot,
  LoadFailed,
  Loading,
  Notice,
  Switch,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { usePolling } from "@/lib/usePolling";
import { useAgentGateway } from "@/store/agentGateway";
import { Technical } from "./Info";
import { serviceStatus } from "./model";
import { PathDialog, type PathTarget } from "./PathDialog";
import { useService } from "./useService";

const MANAGER_MS = 5000;
const SERVE = "agentgate-serve";

/// Agent 服务：启停、随应用启动、服务程序、运行任务和诊断。
export function ServicePage() {
  const { t } = useI18n();
  const { overview, overviewError, manager, managerError } = useAgentGateway();
  const detect = useAgentGateway((state) => state.detect);
  const refreshManager = useAgentGateway((state) => state.refreshManager);
  const [actions, serviceDialog] = useService();
  const [path, setPath] = useState<PathTarget | null>(null);
  const [isCopying, setCopying] = useState(false);

  useEffect(() => {
    void detect();
    void refreshManager();
  }, [detect, refreshManager]);
  usePolling(refreshManager, MANAGER_MS);

  if (!overview) {
    return (
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto flex w-full max-w-[1080px] flex-col px-[34px] pb-10 pt-6">
          <h2 className="pb-3 text-[18px] font-semibold tracking-[-0.02em]">
            Agent Gateway
          </h2>
          {overviewError ? (
            <LoadFailed message={overviewError} onRetry={() => void detect()} />
          ) : (
            <Loading className="px-0" />
          )}
        </div>
        {serviceDialog}
      </div>
    );
  }

  const service = manager?.agent ?? overview.service;
  const status = serviceStatus(manager, managerError);
  const isRunning = manager?.agent.running ?? overview.service.running;
  const isBusy = actions.busy !== null;
  const adapters =
    service.agents.length > 0
      ? service.agents.map((item) => item.id)
      : overview.agents.map((item) => item.id);
  const permissions = [
    ...new Set(service.agents.flatMap((item) => item.permissions)),
  ];
  const list = t("ui.list_comma");
  const diagnostics = [
    "transport     stdio / local IPC",
    `service       ${t(isRunning ? "agents.service.running" : "agents.service.stopped")}`,
    `permissions   ${permissions.join(list) || "read_only"}`,
    `adapters      ${adapters.join(list) || "—"}`,
  ].join("\n");

  const copyDiagnostics = async () => {
    setCopying(true);
    try {
      const text = await api.getAgentGatewayDiagnostics();
      await navigator.clipboard.writeText(text);
      toast("success", t("agents.diagnostics.copied"));
    } catch {
      toast("error", t("gw.copy_failed"));
    } finally {
      setCopying(false);
    }
  };
  const editPath = () =>
    setPath({
      agentId: null,
      name: SERVE,
      path: overview.cli.path ?? "",
      isCustom: overview.cli.detection === "manual",
    });

  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      <div className="mx-auto flex w-full max-w-[1080px] flex-col px-[34px] pb-10 pt-6">
        <div className="flex flex-wrap items-center gap-2.5 pb-3">
          <h2 className="min-w-0 flex-1 text-[18px] font-semibold tracking-[-0.02em]">
            Agent Gateway
          </h2>
          {isRunning ? (
            <>
              <Button
                disabled={isBusy || manager?.agent_starting}
                onClick={() => void actions.end("restart")}
              >
                <RefreshCcw aria-hidden="true" className="h-3.5 w-3.5" />
                {t("agents.service.restart")}
              </Button>
              <Button
                kind="primary"
                disabled={isBusy}
                onClick={() => void actions.end("stop")}
              >
                <Square aria-hidden="true" className="h-3.5 w-3.5" />
                {t("agents.service.stop")}
              </Button>
            </>
          ) : (
            <Button
              kind="primary"
              busy={actions.busy === "start" || manager?.agent_starting}
              disabled={isBusy || !overview.cli.installed}
              onClick={() => void actions.start()}
            >
              <Play aria-hidden="true" className="h-3.5 w-3.5" />
              {t("agents.service.start")}
            </Button>
          )}
        </div>

        <div className="runtime mb-3">
          <Dot tone={status.tone} />
          <span className="font-medium text-text-primary">{t(status.key)}</span>
          <code className="font-mono text-xs">agentgate-serve</code>
          <Link
            to="/agents"
            className="link ml-auto inline-flex items-center gap-1 text-[13px]"
          >
            {t("agents.service.view_callers")}
            <ArrowRight aria-hidden="true" className="h-3.5 w-3.5" />
          </Link>
        </div>

        <div className="flex flex-col gap-2 pb-3 empty:hidden">
          {manager?.agent_start_error && (
            <Notice tone="bad">{t("agents.service.problem")}</Notice>
          )}
          {!overview.cli.installed && (
            <Notice
              tone="bad"
              action={
                <Button onClick={editPath}>{t("agents.set_path")}</Button>
              }
            >
              {t("agents.cli_missing")}
            </Notice>
          )}
        </div>

        <div className="flex min-h-[56px] flex-wrap items-center gap-3 border-b border-border py-3">
          <span className="min-w-0 flex-1">
            {t("agents.service.auto_start")}
          </span>
          <Switch
            label={t("agents.service.auto_start")}
            checked={manager?.agent_auto_start ?? false}
            disabled={!manager || isBusy}
            onChange={(isOn) => void actions.setAutoStart(isOn)}
          />
        </div>

        <div className="flex min-h-[56px] flex-wrap items-center gap-3 border-b border-border py-3">
          <div className="min-w-0 flex-1">
            <div>{t("agents.service.program")}</div>
            <div className="mt-0.5 font-mono text-xs text-text-secondary [overflow-wrap:anywhere]">
              {overview.cli.path ?? t("agents.service.no_path")}
            </div>
          </div>
          <Button onClick={editPath}>
            <Pencil aria-hidden="true" className="h-3.5 w-3.5" />
            {t("agents.service.edit")}
          </Button>
        </div>

        <div className="flex min-h-[56px] flex-wrap items-center gap-3 border-b border-border py-3">
          <span className="min-w-0 flex-1">
            {t("agents.service.running_tasks")}
          </span>
          <div className="flex flex-wrap items-center justify-end gap-3">
            {service.running_tasks.length === 0 ? (
              <span className="text-sm text-text-secondary">
                {t("agents.service.none")}
              </span>
            ) : (
              service.running_tasks.map((taskId) => (
                <Link
                  key={taskId}
                  to={`/agents?task=${encodeURIComponent(taskId)}`}
                  className="link font-mono text-xs"
                >
                  {taskId}
                </Link>
              ))
            )}
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-2 pb-2 pt-6">
          <h2 className="min-w-0 flex-1 text-[18px] font-semibold tracking-[-0.02em]">
            {t("agents.diagnostics")}
          </h2>
          <Button busy={isCopying} onClick={() => void copyDiagnostics()}>
            <Copy aria-hidden="true" className="h-3.5 w-3.5" />
            {t("agents.diagnostics.copy")}
          </Button>
        </div>
        <pre className="whitespace-pre-wrap rounded-md bg-card-secondary px-4 py-3 font-mono text-xs leading-relaxed [overflow-wrap:anywhere]">
          {diagnostics}
        </pre>
        <Technical
          lines={[
            manager?.agent_start_error,
            service.error,
            service.last_error,
          ]}
        />
      </div>
      {path && <PathDialog target={path} onClose={() => setPath(null)} />}
      {serviceDialog}
    </div>
  );
}
