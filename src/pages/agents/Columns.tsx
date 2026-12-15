import type { ReactNode } from "react";
import { openUrl } from "@tauri-apps/plugin-opener";
import { toast } from "@/components/common/Toast";
import { Button, Dot, Switch } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type { AgentTest } from "@/store/agentGateway";
import type {
  AgentGatewayAgentStatus,
  AgentGatewayClientStatus,
  GatewayManagerStatus,
} from "@/lib/bindings";
import type { McpAction } from "./McpDialog";
import { TestOutcome } from "./ToolInspectors";
import {
  agentStatus,
  clientStatus,
  installGuide,
  serviceStatus,
  type Status,
} from "./model";
import type { ServiceActions } from "./useService";

export function Column({
  title,
  children,
}: {
  title: string;
  children: ReactNode;
}) {
  return (
    <section aria-label={title} className="flex min-w-0 flex-col gap-4 py-1">
      <h2 className="text-xs text-text-muted">{title}</h2>
      {children}
    </section>
  );
}

function Tool({
  name,
  status,
  hint,
  children,
}: {
  name: string;
  status: Status;
  hint?: ReactNode;
  children: ReactNode;
}) {
  const { t } = useI18n();
  return (
    <div role="group" aria-label={name} className="flex min-w-0 flex-col gap-1">
      <p className="flex flex-wrap items-baseline gap-x-2">
        <Dot tone={status.tone} />
        <span className="font-semibold">{name}</span>
        <span className="text-text-secondary">{t(status.key)}</span>
      </p>
      {hint && (
        <div className="pl-4 text-xs text-text-secondary [overflow-wrap:anywhere]">
          {hint}
        </div>
      )}
      <div className="flex flex-wrap items-center gap-2 pl-4 pt-1">
        {children}
      </div>
    </div>
  );
}

function DetailsButton({
  name,
  onClick,
}: {
  name: string;
  onClick: () => void;
}) {
  const { t } = useI18n();
  return (
    <Button
      kind="ghost"
      aria-label={`${name} ${t("agents.details")}`}
      onClick={onClick}
    >
      {t("agents.details")}
    </Button>
  );
}

const CLIENT_HINTS = new Set([
  "configured",
  "stale",
  "conflict",
  "unavailable",
  "error",
]);

export function ClientTool({
  client,
  onChange,
  onOpen,
}: {
  client: AgentGatewayClientStatus;
  onChange: (action: McpAction) => void;
  onOpen: () => void;
}) {
  const { t } = useI18n();
  const { name, config_status: state } = client;
  const hintKey =
    state === "unavailable" && client.id === "pi" ? "unavailable_pi" : state;
  return (
    <Tool
      name={name}
      status={clientStatus(client)}
      hint={
        <>
          {CLIENT_HINTS.has(state) && (
            <p>{t(`agents.client_hint.${hintKey}`, { name })}</p>
          )}
          {client.requires_upgrade && client.installed && (
            <p className="text-warning">
              {t("agents.client_upgrade", { name })}
            </p>
          )}
        </>
      }
    >
      {state === "not_configured" && (
        <Button onClick={() => onChange("connect")}>
          {t("agents.connect")}
        </Button>
      )}
      {state === "stale" && (
        <Button onClick={() => onChange("connect")}>
          {t("agents.update")}
        </Button>
      )}
      {client.managed && (
        <Button kind="ghost" onClick={() => onChange("disconnect")}>
          {t("agents.disconnect")}
        </Button>
      )}
      <DetailsButton name={name} onClick={onOpen} />
    </Tool>
  );
}

const AGENT_HINTS = new Set([
  "unverified",
  "not_configured",
  "not_executable",
  "not_installed",
  "error",
]);

export function AgentTool({
  agent,
  test,
  canTest,
  onTest,
  onOpen,
}: {
  agent: AgentGatewayAgentStatus;
  test: AgentTest | undefined;
  canTest: boolean;
  onTest: () => void;
  onOpen: () => void;
}) {
  const { t } = useI18n();
  const { name, state } = agent;
  const guide = installGuide(agent.id);
  const isTesting = test?.status === "running";
  return (
    <Tool
      name={name}
      status={agentStatus(agent, test)}
      hint={
        test && !isTesting ? (
          <TestOutcome test={test} name={name} />
        ) : (
          AGENT_HINTS.has(state) && (
            <p>{t(`agents.agent_hint.${state}`, { name })}</p>
          )
        )
      }
    >
      {state === "not_installed" && guide && (
        <Button onClick={() => void openPage(guide, t)}>
          {t("agents.install")}
        </Button>
      )}
      {agent.installed && (
        <Button
          busy={isTesting}
          disabled={!canTest || !agent.available}
          onClick={onTest}
        >
          {t(isTesting ? "agents.agent.testing" : "agents.test")}
        </Button>
      )}
      <DetailsButton name={name} onClick={onOpen} />
    </Tool>
  );
}

export function ServiceTool({
  manager,
  error,
  actions,
  canStart,
  onOpen,
}: {
  manager: GatewayManagerStatus | null;
  error: string | null;
  actions: ServiceActions;
  canStart: boolean;
  onOpen: () => void;
}) {
  const { t } = useI18n();
  const service = manager?.agent;
  const isRunning = service?.running ?? false;
  const isStarting = manager?.agent_starting ?? false;
  const isBusy = actions.busy !== null;
  const taskCount = service?.running_tasks.length ?? 0;
  const problem = service?.error ?? manager?.agent_start_error;
  const hint = !service
    ? error
    : isRunning
      ? t(taskCount > 0 ? "agents.service.tasks" : "agents.service.idle", {
          n: taskCount,
        })
      : t(problem ? "agents.service.problem" : "agents.service.stopped_hint");
  return (
    <>
      <Tool
        name={t("agents.service.name")}
        status={serviceStatus(manager, error)}
        hint={hint}
      >
        {service && !isRunning && (
          <Button
            busy={actions.busy === "start" || isStarting}
            disabled={isBusy || !canStart}
            onClick={() => void actions.start()}
          >
            {t("agents.service.start")}
          </Button>
        )}
        {isRunning && (
          <>
            <Button
              busy={actions.busy === "stop"}
              disabled={isBusy}
              onClick={() => void actions.end("stop")}
            >
              {t("agents.service.stop")}
            </Button>
            <Button
              busy={actions.busy === "restart"}
              disabled={isBusy}
              onClick={() => void actions.end("restart")}
            >
              {t("agents.service.restart")}
            </Button>
          </>
        )}
        <DetailsButton name={t("agents.service.name")} onClick={onOpen} />
      </Tool>
      {manager && (
        <div className="flex items-center gap-3 pl-4">
          <Switch
            label={t("agents.service.auto_start")}
            checked={manager.agent_auto_start}
            disabled={isBusy}
            onChange={(isOn) => void actions.setAutoStart(isOn)}
          />
          <span aria-hidden="true" className="text-text-secondary">
            {t("agents.service.auto_start")}
          </span>
        </div>
      )}
    </>
  );
}

export async function openPage(
  url: string,
  t: ReturnType<typeof useI18n>["t"]
) {
  try {
    await openUrl(url);
  } catch (reason) {
    toast("error", t("agents.open_failed", { error: String(reason) }));
  }
}
