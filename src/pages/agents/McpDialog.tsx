import { useState } from "react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import { Button, Dialog } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useAgentGateway } from "@/store/agentGateway";
import type { AgentGatewayClientStatus } from "@/lib/bindings";
import { Technical } from "./Info";
import { agentErrorText } from "./model";

export type McpAction = "connect" | "disconnect";

/// 写外部工具的配置前，先摊开给用户看：哪个文件、哪一段、从什么变成什么。
export function McpDialog({
  client,
  action,
  onClose,
}: {
  client: AgentGatewayClientStatus;
  action: McpAction;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const detect = useAgentGateway((s) => s.detect);
  const [isBusy, setBusy] = useState(false);
  const [error, setError] = useState<api.AppError | null>(null);
  const { name } = client;
  const isRemoval = action === "disconnect";
  const isUpdate = !isRemoval && client.config_status === "stale";
  const kind = isRemoval ? "disconnect" : isUpdate ? "update" : "connect";
  const current = [client.command, ...client.args].filter(Boolean).join(" ");
  const snippet = client.id === "pi" ? client.copy_json : client.copy_toml;

  const submit = async () => {
    setBusy(true);
    setError(null);
    try {
      await (isRemoval
        ? api.removeAgentGatewayMcp(client.id, true)
        : api.configureAgentGatewayMcp(client.id, true));
      toast(
        "success",
        t(isRemoval ? "agents.mcp.disconnected" : "agents.mcp.connected", {
          name,
        })
      );
      onClose();
    } catch (reason) {
      setError(reason as api.AppError);
      setBusy(false);
    }
    await detect();
  };

  return (
    <Dialog
      open
      wide
      locked={isBusy}
      title={t(`agents.mcp.${kind}_title`, { name })}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose} disabled={isBusy} data-autofocus>
            {t("ui.cancel")}
          </Button>
          <Button
            kind={isRemoval ? "danger-solid" : "primary"}
            busy={isBusy}
            onClick={() => void submit()}
          >
            {t(`agents.mcp.${kind}`)}
          </Button>
        </>
      }
    >
      <p>
        {t(
          isRemoval
            ? "agents.mcp.will_remove"
            : isUpdate
              ? "agents.mcp.will_update"
              : "agents.mcp.will_add"
        )}
      </p>
      <code className="font-mono text-xs [overflow-wrap:anywhere]">
        {client.config_path}
      </code>
      {(isRemoval || isUpdate) && (
        <Entry label={t("agents.mcp.current")} text={current} />
      )}
      {!isRemoval && (
        <Entry
          label={isUpdate ? t("agents.mcp.after") : undefined}
          text={snippet}
        />
      )}
      <p className="text-xs text-text-muted">
        {t("agents.mcp.after_note", { name })}
      </p>
      {error && (
        <div className="flex flex-col gap-1">
          <p role="alert" className="text-error">
            {agentErrorText(error, t)}
          </p>
          <Technical lines={[error.message]} />
        </div>
      )}
    </Dialog>
  );
}

function Entry({ label, text }: { label?: string; text: string }) {
  return (
    <div className="flex min-w-0 flex-col gap-1">
      {label && <span className="text-xs text-text-muted">{label}</span>}
      <pre className="max-h-52 overflow-auto whitespace-pre-wrap rounded-md bg-hover px-3 py-2 font-mono text-xs [overflow-wrap:anywhere]">
        {text}
      </pre>
    </div>
  );
}
