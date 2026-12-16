import { useEffect, useState } from "react";
import { ArrowRight, RefreshCcw } from "lucide-react";
import { Link, useSearchParams } from "react-router-dom";
import {
  Button,
  Dot,
  LoadFailed,
  Loading,
  Notice,
  useConfirm,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { usePolling } from "@/lib/usePolling";
import { useAgentGateway } from "@/store/agentGateway";
import type { AgentGatewayAgentStatus } from "@/lib/bindings";
import { McpDialog, type McpAction } from "./agents/McpDialog";
import { isReady } from "./agents/model";
import { PathDialog, type PathTarget } from "./agents/PathDialog";
import { AgentRow, ClientRow, openPage } from "./agents/Rows";
import { ServiceInspector } from "./agents/ServiceInspector";
import { TaskInspector } from "./agents/TaskInspector";
import { TaskList } from "./agents/TaskList";
import { AgentInspector, ClientInspector } from "./agents/ToolInspectors";
import { TryIt } from "./agents/TryIt";

const MANAGER_MS = 5000;
const SERVE = "agentgate-serve";

/// Agent 互调：外部 Agent、调用端和派过的任务都在这一页。
/// 右侧详情写在网址里（?task= / ?agent= / ?client= / ?service=1）。
export function AgentGateway() {
  const { t } = useI18n();
  const [params, setParams] = useSearchParams();
  const store = useAgentGateway();
  const { overview, overviewError, isDetecting, manager, managerError } = store;
  const { detect, refreshManager } = store;
  const [ask, confirmDialog] = useConfirm();
  const [mcp, setMcp] = useState<{ id: string; action: McpAction } | null>(
    null
  );
  const [path, setPath] = useState<PathTarget | null>(null);

  useEffect(() => {
    void detect();
    void refreshManager();
  }, [detect, refreshManager]);
  usePolling(refreshManager, MANAGER_MS);

  const head = (
    <div className="flex flex-wrap items-center gap-2.5 pb-3">
      <h2 className="min-w-0 flex-1 text-base font-semibold tracking-[-0.02em]">
        {t("agents.external")}
      </h2>
      <Button busy={isDetecting} onClick={() => void detect()}>
        {!isDetecting && (
          <RefreshCcw aria-hidden="true" className="h-3.5 w-3.5" />
        )}
        {t("agents.detect")}
      </Button>
    </div>
  );

  if (!overview) {
    return (
      <div className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto flex w-full max-w-[1056px] flex-col px-8 pb-10 pt-6">
          {head}
          {overviewError ? (
            <LoadFailed message={overviewError} onRetry={() => void detect()} />
          ) : (
            <div>
              <Loading className="px-0" />
              <p className="text-text-muted">{t("agents.detecting")}</p>
            </div>
          )}
        </div>
      </div>
    );
  }

  const { agents, clients, cli } = overview;
  const agentName = (id: string) =>
    agents.find((agent) => agent.id === id)?.name ?? id;
  const opened = {
    task: params.get("task"),
    agent: agents.find((agent) => agent.id === params.get("agent")),
    client: clients.find((client) => client.id === params.get("client")),
    isService: params.has("service"),
  };
  const open = (next: Record<string, string>) => setParams(next);
  const close = () => setParams({});
  const mcpClient = clients.find((client) => client.id === mcp?.id);
  const ready = agents.filter((agent) => isReady(agent, store.tests[agent.id]));
  const isRunning = manager?.agent.running ?? overview.service.running;
  const isStarting = manager?.agent_starting ?? false;
  const runtimeKey = isRunning
    ? "agents.runtime.running"
    : isStarting
      ? "agents.runtime.starting"
      : managerError
        ? "agents.runtime.unknown"
        : "agents.runtime.stopped";

  const askTest = (agent: AgentGatewayAgentStatus) =>
    ask({
      title: t("agents.test.title", { name: agent.name }),
      body: t("agents.test.body", { name: agent.name }),
      confirmLabel: t("agents.test.confirm"),
      run: () => {
        void store.test(agent.id);
      },
    });
  const editCliPath = () =>
    setPath({
      agentId: null,
      name: SERVE,
      path: cli.path ?? "",
      isCustom: cli.detection === "manual",
    });
  const editAgentPath = (agent: AgentGatewayAgentStatus) =>
    setPath({
      agentId: agent.id,
      name: agent.name,
      path: agent.configured_path ?? agent.executable ?? "",
      isCustom: agent.configured_path !== null,
    });

  return (
    <div className="flex h-full min-w-0">
      <div className="min-w-0 flex-1 overflow-y-auto">
        <div className="mx-auto flex w-full max-w-[1056px] flex-col px-8 pb-10 pt-6">
          {head}
          <div className="runtime mb-3">
            <Dot tone={isRunning ? "live" : managerError ? "bad" : "neutral"} />
            <span className="font-medium text-text-primary">
              {t(runtimeKey)}
            </span>
            <code className="min-w-0 font-mono text-xs">
              agentgate-serve · MCP stdio
            </code>
            <Link
              to="/service"
              className="link ml-auto inline-flex items-center gap-1"
            >
              {t("agents.manage_service")}
              <ArrowRight aria-hidden className="size-3.5" />
            </Link>
          </div>
          <div className="flex flex-col gap-2 pb-3 empty:hidden">
            {overviewError && (
              <Notice tone="warn">
                {t("agents.detect_failed", { error: overviewError })}
              </Notice>
            )}
            {!cli.installed && (
              <Notice
                tone="bad"
                action={
                  <div className="flex flex-none gap-2">
                    <Button onClick={() => void openPage(cli.download_url, t)}>
                      {t("agents.download")}
                    </Button>
                    <Button onClick={editCliPath}>
                      {t("agents.set_path")}
                    </Button>
                  </div>
                }
              >
                {t("agents.cli_missing")}
              </Notice>
            )}
          </div>
          <div className="rounded-lg shadow-hairline">
            {agents.length === 0 && (
              <p className="py-2 text-text-secondary">
                {t("agents.none_detected")}
              </p>
            )}
            {agents.map((agent) => (
              <AgentRow
                key={agent.id}
                agent={agent}
                test={store.tests[agent.id]}
                canTest={cli.installed}
                onTest={() => askTest(agent)}
                onEditPath={() => editAgentPath(agent)}
                onOpen={() => open({ agent: agent.id })}
              />
            ))}
          </div>

          <div className="flex flex-wrap items-center gap-2 pb-2 pt-6">
            <h2 className="min-w-0 flex-1 text-base font-semibold tracking-[-0.02em]">
              {t("agents.callers")}
            </h2>
          </div>
          <div className="rounded-lg shadow-hairline">
            {clients.length === 0 && (
              <p className="py-2 text-text-secondary">
                {t("agents.clients.none")}
              </p>
            )}
            {clients.map((client) => (
              <ClientRow
                key={client.id}
                client={client}
                onChange={(action) => setMcp({ id: client.id, action })}
                onOpen={() => open({ client: client.id })}
              />
            ))}
          </div>

          <TryIt agents={ready.length > 0 ? ready : agents} />
          <TaskList
            agentName={agentName}
            selectedId={opened.task}
            onSelect={(task) => open({ task: task.task_id, by: task.agent })}
          />
        </div>
      </div>
      {opened.task && (
        <TaskInspector
          key={opened.task}
          taskId={opened.task}
          agentName={
            params.has("by") ? agentName(params.get("by") ?? "") : null
          }
          onClose={close}
        />
      )}
      {opened.client && (
        <ClientInspector client={opened.client} onClose={close} />
      )}
      {opened.agent && (
        <AgentInspector
          agent={opened.agent}
          test={store.tests[opened.agent.id]}
          service={manager?.agent ?? overview.service}
          onSetPath={() => opened.agent && editAgentPath(opened.agent)}
          onClose={close}
        />
      )}
      {opened.isService && (
        <ServiceInspector
          overview={overview}
          manager={manager}
          onSetPath={editCliPath}
          onClose={close}
        />
      )}
      {mcp && mcpClient && (
        <McpDialog
          client={mcpClient}
          action={mcp.action}
          onClose={() => setMcp(null)}
        />
      )}
      {path && <PathDialog target={path} onClose={() => setPath(null)} />}
      {confirmDialog}
    </div>
  );
}
