import { useI18n } from "@/lib/i18n";
import type { AgentGatewayAgentStatus } from "@/lib/bindings";

/// 外部调用端会依次用到这三个工具；下面给一份能直接改的只读样例。
export function TryIt({ agents }: { agents: AgentGatewayAgentStatus[] }) {
  const { t } = useI18n();
  const agent = agents[0];
  const sample = agent
    ? JSON.stringify(
        {
          agent: agent.id,
          cwd: "/abs/path/to/workspace",
          prompt: t("agents.try.prompt", { agent: agent.id }),
          permission: "read_only",
        },
        null,
        2
      )
    : null;
  return (
    <section aria-label={t("agents.try.title")} className="pt-6">
      <h2 className="pb-2 text-base font-semibold tracking-[-0.02em]">
        {t("agents.try.title")}
      </h2>
      <pre className="whitespace-pre-wrap rounded-md bg-card-secondary px-4 py-3 font-mono text-xs leading-relaxed [overflow-wrap:anywhere]">
        {`agent_list  →  agent_run  →  agent_status${sample ? `\n${sample}` : ""}`}
      </pre>
    </section>
  );
}
