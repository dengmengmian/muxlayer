import { openUrl } from "@tauri-apps/plugin-opener";
import { Braces, FileCode2, Terminal, type LucideIcon } from "lucide-react";
import { toast } from "@/components/common/Toast";
import { Button, Dot, TONE_TEXT } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { tileTone } from "@/lib/tiles";
import type { AgentTest } from "@/store/agentGateway";
import type {
  AgentGatewayAgentStatus,
  AgentGatewayClientStatus,
} from "@/lib/bindings";
import type { McpAction } from "./McpDialog";
import { TestOutcome } from "./ToolInspectors";
import { agentStatus, clientStatus, installGuide, type Status } from "./model";

function StatusLine({ status }: { status: Status }) {
  const { t } = useI18n();
  return (
    <span
      className={cn(
        "flex flex-none items-center gap-1.5 text-xs font-medium",
        TONE_TEXT[status.tone]
      )}
    >
      <Dot tone={status.tone} />
      {t(status.key)}
    </span>
  );
}

const AGENT_ICONS: Record<string, LucideIcon> = {
  "codex-native": FileCode2,
  "claude-code": Braces,
};

const AGENT_TONES: Record<string, string> = {
  "codex-native": "blue",
  "claude-code": "orange",
};

const AGENT_HINTS = new Set([
  "unverified",
  "not_configured",
  "not_executable",
  "not_installed",
  "error",
]);

export function AgentRow({
  agent,
  test,
  canTest,
  onTest,
  onEditPath,
  onOpen,
}: {
  agent: AgentGatewayAgentStatus;
  test: AgentTest | undefined;
  canTest: boolean;
  onTest: () => void;
  onEditPath: () => void;
  onOpen: () => void;
}) {
  const { t } = useI18n();
  const { name, state } = agent;
  const status = agentStatus(agent, test);
  const guide = installGuide(agent.id);
  const Icon = AGENT_ICONS[agent.id] ?? Terminal;
  const isTesting = test?.status === "running";
  const path = agent.configured_path ?? agent.executable;
  const hint =
    test && test.status !== "running" ? (
      <TestOutcome test={test} name={name} />
    ) : AGENT_HINTS.has(state) ? (
      t(`agents.agent_hint.${state}`, { name })
    ) : null;
  return (
    <div role="group" aria-label={name} className="border-b border-border">
      <div className="flex min-h-[56px] flex-wrap items-center gap-x-3 gap-y-2 py-3">
        <span
          aria-hidden="true"
          className={cn(
            "tile tile-lg",
            `tone-${AGENT_TONES[agent.id] ?? tileTone(name)}`
          )}
        >
          <Icon className="h-5 w-5" />
        </span>
        <button
          type="button"
          aria-label={`${name} ${t("agents.details")}`}
          onClick={onOpen}
          className="min-w-0 flex-1 text-left"
        >
          <span className="block text-[21px] font-semibold leading-tight tracking-[-0.02em]">
            {name}
          </span>
          <span className="mt-0.5 block font-mono text-xs leading-relaxed text-text-secondary [overflow-wrap:anywhere]">
            {path ?? "—"}
          </span>
        </button>
        <StatusLine status={status} />
        <div className="flex flex-none flex-wrap items-center justify-end gap-2">
          {state === "not_installed" && guide && (
            <Button onClick={() => void openPage(guide, t)}>
              {t("agents.install")}
            </Button>
          )}
          <Button onClick={onEditPath}>{t("agents.edit_path")}</Button>
          {agent.installed && (
            <Button
              busy={isTesting}
              disabled={!canTest || !agent.available}
              onClick={onTest}
            >
              {t(isTesting ? "agents.agent.testing" : "agents.test")}
            </Button>
          )}
        </div>
      </div>
      {hint && (
        <div className="pb-3 pl-[56px] text-xs text-text-secondary [overflow-wrap:anywhere]">
          {hint}
        </div>
      )}
    </div>
  );
}

const CLIENT_HINTS = new Set(["stale", "conflict", "unavailable", "error"]);

export function ClientRow({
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
  const showHint = CLIENT_HINTS.has(state) || client.requires_upgrade;
  return (
    <div role="group" aria-label={name} className="border-b border-border">
      <div className="flex min-h-[56px] flex-wrap items-center gap-x-3 gap-y-2 py-3">
        <button
          type="button"
          aria-label={`${name} ${t("agents.details")}`}
          onClick={onOpen}
          className="min-w-0 flex-1 text-left"
        >
          <span className="block text-sm font-medium">{name}</span>
          <span className="mt-0.5 block font-mono text-xs leading-relaxed text-text-secondary [overflow-wrap:anywhere]">
            {client.config_path}
          </span>
        </button>
        <StatusLine status={clientStatus(client)} />
        <div className="flex flex-none flex-wrap items-center justify-end gap-2">
          {state === "not_configured" && (
            <Button onClick={() => onChange("connect")}>
              {t("agents.mcp.configure")}
            </Button>
          )}
          {state === "stale" && (
            <Button onClick={() => onChange("connect")}>
              {t("agents.mcp.update_config")}
            </Button>
          )}
          {client.managed && (
            <Button onClick={() => onChange("disconnect")}>
              {t("agents.mcp.remove")}
            </Button>
          )}
        </div>
      </div>
      {showHint && (
        <div className="flex flex-col gap-1 pb-3 text-xs text-text-secondary [overflow-wrap:anywhere]">
          {CLIENT_HINTS.has(state) && (
            <p>{t(`agents.client_hint.${hintKey}`, { name })}</p>
          )}
          {client.requires_upgrade && client.installed && (
            <p className="text-warning">
              {t("agents.client_upgrade", { name })}
            </p>
          )}
        </div>
      )}
    </div>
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
