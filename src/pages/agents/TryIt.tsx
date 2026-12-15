import { useState } from "react";
import { CopyAction } from "@/components/common/CopyAction";
import { Segmented } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type {
  AgentGatewayAgentStatus,
  AgentGatewayClientStatus,
} from "@/lib/bindings";

/// 两头都通了，给一句能直接用的话；还没通，就说差哪一步。
export function TryIt({
  agents,
  clients,
}: {
  agents: AgentGatewayAgentStatus[];
  clients: AgentGatewayClientStatus[];
}) {
  const { t } = useI18n();
  const [choice, setChoice] = useState("");
  const agent = agents.find((item) => item.id === choice) ?? agents[0];
  const isReady = agent !== undefined && clients.length > 0;
  return (
    <section
      aria-label={t("agents.try.title")}
      className="flex flex-col gap-2 border-t border-border px-6 py-4"
    >
      <div className="flex flex-wrap items-center gap-3">
        <h2 className="flex-1 font-semibold">{t("agents.try.title")}</h2>
        {isReady && agents.length > 1 && (
          <Segmented
            label={t("agents.try.to")}
            value={agent.id}
            options={agents.map((item) => [item.id, item.name] as const)}
            onChange={setChoice}
          />
        )}
      </div>
      {!isReady ? (
        <p className="text-text-secondary">
          {t(agent ? "agents.try.no_client" : "agents.try.no_agent")}
        </p>
      ) : (
        <>
          <p className="text-text-secondary">
            {t("agents.try.ready", {
              names: clients
                .map((client) => client.name)
                .join(t("ui.list_comma")),
            })}
          </p>
          <div className="flex items-start gap-3">
            <p className="min-w-0 flex-1 rounded-md bg-hover px-3 py-2 [overflow-wrap:anywhere]">
              {t("agents.try.prompt", { agent: agent.id })}
            </p>
            <CopyAction
              text={t("agents.try.prompt", { agent: agent.id })}
              label={t("agents.try.copy")}
            />
          </div>
        </>
      )}
    </section>
  );
}
