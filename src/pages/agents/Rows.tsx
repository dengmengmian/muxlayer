import { openUrl } from "@tauri-apps/plugin-opener";

import { toast } from "@/components/common/Toast";
import { Button, Dot, TONE_TEXT } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { ToolLogo } from "@/components/ui/ToolLogo";
import type { AgentTest } from "@/store/agentGateway";
import type { AgentGatewayAgentStatus } from "@/lib/bindings";
import { TestOutcome } from "./ToolInspectors";
import { agentStatus, installGuide, type Status } from "./model";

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

const AGENT_HINTS = new Set([
  "unverified",
  "not_configured",
  "not_executable",
  "not_installed",
  "error",
  "disabled",
  "untrusted",
  "degraded",
  "auth_required",
  "unsupported_version",
  "unsupported_platform",
  "missing_dependency",
]);

export function AgentRow({
  agent,
  test,
  canTest,
  onTest,
  onEditPath,
  onToggleEnabled,
  onRemoveManifest,
  onOpen,
}: {
  agent: AgentGatewayAgentStatus;
  test: AgentTest | undefined;
  canTest: boolean;
  onTest: () => void;
  onEditPath: () => void;
  onToggleEnabled?: () => void;
  onRemoveManifest?: () => void;
  onOpen: () => void;
}) {
  const { t } = useI18n();
  const { name, state } = agent;
  const status = agentStatus(agent, test);
  const guide = agent.website ?? installGuide(agent.id);

  const isTesting = test?.status === "running";
  const path = agent.configured_path ?? agent.executable;
  const hint =
    test && test.status !== "running" ? (
      <TestOutcome test={test} name={name} />
    ) : AGENT_HINTS.has(state) ? (
      agent.install_hint && state === "not_installed" ? (
        agent.install_hint
      ) : (
        t(`agents.agent_hint.${state}`, { name })
      )
    ) : null;
  return (
    <div
      role="group"
      aria-label={name}
      className="border-b border-border px-4 last:border-0 hover:bg-hover"
    >
      <div className="flex min-h-[56px] flex-wrap items-center gap-x-3 gap-y-2 py-3">
        <ToolLogo id={agent.id} name={name} />
        <button
          type="button"
          aria-label={`${name} ${t("agents.details")}`}
          onClick={onOpen}
          className="min-w-0 flex-1 text-left"
        >
          <span className="block text-base font-semibold leading-tight tracking-[-0.02em]">
            {name}
          </span>
          <span className="mt-0.5 block font-mono text-xs leading-relaxed text-text-secondary [overflow-wrap:anywhere]">
            {path ?? "—"}
          </span>
          <span className="mt-0.5 block text-xs text-text-muted">
            {t(`agents.source.${agent.registry_source}`)}
            {" · "}
            {agent.protocol || "—"} / {agent.adapter || "—"}
            {agent.capabilities.length > 0 && (
              <>
                {" · "}
                {agent.capabilities.join(", ")}
              </>
            )}
          </span>
        </button>
        <StatusLine status={status} />
        <div className="flex flex-none flex-wrap items-center justify-end gap-2">
          {state === "not_installed" && guide && (
            <Button onClick={() => void openPage(guide, t)}>
              {t("agents.install")}
            </Button>
          )}
          {onToggleEnabled && (
            <Button onClick={onToggleEnabled}>
              {t(agent.enabled ? "agents.disable" : "agents.enable")}
            </Button>
          )}
          {onRemoveManifest && (
            <Button onClick={onRemoveManifest}>
              {t("agents.remove_manifest")}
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
        <div className="pb-3 pl-9 text-xs text-text-secondary [overflow-wrap:anywhere]">
          {hint}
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
