import { useEffect, useState } from "react";
import { RefreshCcw } from "lucide-react";
import { useSearchParams } from "react-router-dom";
import {
  Button,
  LoadFailed,
  Loading,
  Notice,
  PageHead,
  Tag,
  useConfirm,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { usePolling } from "@/lib/usePolling";
import { useAgentGateway } from "@/store/agentGateway";
import type { AgentGatewayAgentStatus } from "@/lib/bindings";
import {
  AgentTool,
  ClientTool,
  Column,
  openPage,
  ServiceTool,
} from "./agents/Columns";
import { McpDialog, type McpAction } from "./agents/McpDialog";
import { isReady } from "./agents/model";
import { PathDialog, type PathTarget } from "./agents/PathDialog";
import { ServiceInspector } from "./agents/ServiceInspector";
import { TaskInspector } from "./agents/TaskInspector";
import { TaskList } from "./agents/TaskList";
import { AgentInspector, ClientInspector } from "./agents/ToolInspectors";
import { TryIt } from "./agents/TryIt";
import { useService } from "./agents/useService";

const MANAGER_MS = 5000;
const SERVE = "agentgate-serve";

/// Agent 互调：谁派任务、中间的服务、谁干活，以及派过的任务。
/// 右侧详情写在网址里（?task= / ?agent= / ?client= / ?service=1）。
export function AgentGateway() {
  const { t } = useI18n();
  const [params, setParams] = useSearchParams();
  const store = useAgentGateway();
  const { overview, overviewError, isDetecting, manager, tests } = store;
  const { detect, refreshManager } = store;
  const [service, serviceDialog] = useService();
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
    <PageHead
      title={
        <span className="flex items-center gap-2">
          {t("agents.title")}
          <span className="font-normal">
            <Tag>{t("agents.trial")}</Tag>
          </span>
        </span>
      }
      subtitle={t("agents.intro")}
      actions={
        <Button busy={isDetecting} onClick={() => void detect()}>
          {!isDetecting && (
            <RefreshCcw aria-hidden="true" className="h-3.5 w-3.5" />
          )}
          {t("agents.detect")}
        </Button>
      }
    />
  );
  if (!overview) {
    return (
      <>
        {head}
        {overviewError ? (
          <LoadFailed message={overviewError} onRetry={() => void detect()} />
        ) : (
          <div>
            <Loading />
            <p className="px-6 text-text-muted">{t("agents.detecting")}</p>
          </div>
        )}
      </>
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
        {head}
        <div className="flex flex-col gap-2 px-6 pb-3 empty:hidden">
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
                  <Button onClick={editCliPath}>{t("agents.set_path")}</Button>
                </div>
              }
            >
              {t("agents.cli_missing")}
            </Notice>
          )}
        </div>
        <div className="grid grid-cols-1 gap-x-8 gap-y-6 border-t border-border px-6 py-4 @min-[720px]/main:grid-cols-3">
          <Column title={t("agents.callers")}>
            {clients.map((client) => (
              <ClientTool
                key={client.id}
                client={client}
                onChange={(action) => setMcp({ id: client.id, action })}
                onOpen={() => open({ client: client.id })}
              />
            ))}
          </Column>
          <Column title={t("agents.service")}>
            <ServiceTool
              manager={manager}
              error={store.managerError}
              actions={service}
              canStart={cli.installed}
              onOpen={() => open({ service: "1" })}
            />
          </Column>
          <Column title={t("agents.workers")}>
            {agents.map((agent) => (
              <AgentTool
                key={agent.id}
                agent={agent}
                test={tests[agent.id]}
                canTest={cli.installed}
                onTest={() => askTest(agent)}
                onOpen={() => open({ agent: agent.id })}
              />
            ))}
          </Column>
        </div>
        <TryIt
          agents={agents.filter((agent) => isReady(agent, tests[agent.id]))}
          clients={clients.filter(
            (client) => client.config_status === "configured"
          )}
        />
        <TaskList
          agentName={agentName}
          selectedId={opened.task}
          onSelect={(task) => open({ task: task.task_id, by: task.agent })}
        />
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
          test={tests[opened.agent.id]}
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
      {serviceDialog}
      {confirmDialog}
    </div>
  );
}
