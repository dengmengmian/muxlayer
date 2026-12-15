import { CopyAction } from "@/components/common/CopyAction";
import {
  Button,
  Dot,
  Inspector,
  InspectorSection,
  Notice,
} from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type { AgentTest } from "@/store/agentGateway";
import type {
  AgentGatewayAgentStatus,
  AgentGatewayClientStatus,
  AgentGatewayServiceStatus,
} from "@/lib/bindings";
import { Info, Technical } from "./Info";
import { agentErrorText, agentStatus, clientStatus } from "./model";

function StatusLine({ status }: { status: ReturnType<typeof clientStatus> }) {
  const { t } = useI18n();
  return (
    <span className="flex items-center gap-2">
      <Dot tone={status.tone} />
      {t(status.key)}
    </span>
  );
}

export function ClientInspector({
  client,
  onClose,
}: {
  client: AgentGatewayClientStatus;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const snippet = client.id === "pi" ? client.copy_json : client.copy_toml;
  return (
    <Inspector
      title={client.name}
      subtitle={<StatusLine status={clientStatus(client)} />}
      onClose={onClose}
    >
      <InspectorSection>
        {client.requires_upgrade && (
          <Notice tone="warn">
            {t("agents.client_upgrade", { name: client.name })}
          </Notice>
        )}
        <Info
          items={[
            { label: t("agents.info.version"), value: client.version },
            {
              label: t("agents.info.path"),
              value: client.executable,
              copy: client.executable,
            },
            {
              label: t("agents.info.config"),
              value: client.config_path,
              copy: client.config_path,
            },
            { label: t("agents.info.mcp_name"), value: client.mcp_name },
            {
              label: t("agents.info.command"),
              value: [client.command, ...client.args].filter(Boolean).join(" "),
            },
          ]}
        />
        {snippet && (
          <div>
            <CopyAction text={snippet} label={t("agents.copy_config")} />
          </div>
        )}
        <Technical
          lines={[client.error, client.warning, client.compatibility]}
        />
      </InspectorSection>
    </Inspector>
  );
}

const CODEX = "codex-native";

export function AgentInspector({
  agent,
  test,
  service,
  onSetPath,
  onClose,
}: {
  agent: AgentGatewayAgentStatus;
  test: AgentTest | undefined;
  service: AgentGatewayServiceStatus;
  onSetPath: () => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const registered = service.agents.find((item) => item.id === agent.id);
  const isCodex = agent.id === CODEX;
  return (
    <Inspector
      title={agent.name}
      subtitle={<StatusLine status={agentStatus(agent, test)} />}
      onClose={onClose}
    >
      {test && test.status !== "running" && (
        <InspectorSection title={t("agents.agent.last_test")}>
          <TestOutcome test={test} name={agent.name} />
          <Technical
            lines={
              test.status === "done"
                ? [test.result.error, test.result.final_answer]
                : [test.error.message]
            }
          />
        </InspectorSection>
      )}
      <InspectorSection>
        <Info
          items={[
            {
              label: t("agents.info.auth"),
              value: t(`agents.auth.${agent.auth_state}`),
            },
            {
              label: t("agents.info.permissions"),
              value: registered?.permissions
                .map((name) => t(`agents.permission.${name}`, name))
                .join(t("ui.comma")),
            },
            {
              label: t("agents.info.registered"),
              value:
                service.running &&
                t(
                  registered
                    ? "agents.info.registered_yes"
                    : "agents.info.registered_no"
                ),
            },
            {
              label: t("agents.info.model"),
              value: isCodex ? t("agents.info.model_codex") : agent.model,
            },
            { label: t("agents.info.version"), value: agent.version },
            {
              label: agent.configured_path
                ? t("agents.info.custom_path")
                : t("agents.info.path"),
              value: agent.executable,
              copy: agent.executable,
            },
            {
              label: t("agents.info.config"),
              value: isCodex ? null : agent.config_path,
              copy: agent.config_path,
            },
          ]}
        />
        <div>
          <Button onClick={onSetPath}>{t("agents.set_path")}</Button>
        </div>
        <Technical lines={[agent.error, ...agent.warnings]} />
      </InspectorSection>
    </Inspector>
  );
}

/// 一次真实测试的结论。原因取自后端给的分类，不去认错误原文。
export function TestOutcome({ test, name }: { test: AgentTest; name: string }) {
  const { t } = useI18n();
  if (test.status === "running") return null;
  if (test.status === "failed") return <p>{agentErrorText(test.error, t)}</p>;
  const { failure, duration_ms } = test.result;
  return (
    <p>
      {failure
        ? t(`agents.test.${failure}`, { name })
        : t("agents.test.passed", {
            seconds: Math.max(1, Math.round(duration_ms / 1000)),
          })}
    </p>
  );
}
