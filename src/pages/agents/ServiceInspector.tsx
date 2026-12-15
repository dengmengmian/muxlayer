import { useState } from "react";
import * as api from "@/lib/api";
import { CopyAction } from "@/components/common/CopyAction";
import { toast } from "@/components/common/Toast";
import { Button, Inspector, InspectorSection } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type {
  AgentGatewayOverview,
  GatewayManagerStatus,
} from "@/lib/bindings";
import { Info, Technical } from "./Info";

/// 服务、命令行工具、诊断，还有给其他工具用的配置。
export function ServiceInspector({
  overview,
  manager,
  onSetPath,
  onClose,
}: {
  overview: AgentGatewayOverview;
  manager: GatewayManagerStatus | null;
  onSetPath: () => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const [isCopying, setCopying] = useState(false);
  const service = manager?.agent ?? overview.service;
  const sample = overview.clients.find((client) => client.copy_json);

  const copyDiagnostics = async () => {
    setCopying(true);
    try {
      const text = await api.getAgentGatewayDiagnostics();
      await navigator.clipboard.writeText(text);
      toast("success", t("agents.diagnostics.copied"));
    } catch (reason) {
      toast("error", messageOf(reason, t("gw.copy_failed")));
    } finally {
      setCopying(false);
    }
  };
  const openFolder = async () => {
    try {
      await api.openAgentGatewayDataDir();
    } catch (reason) {
      toast("error", t("agents.open_failed", { error: messageOf(reason, "") }));
    }
  };

  return (
    <Inspector title={t("agents.service")} onClose={onClose}>
      <InspectorSection>
        <Info
          items={[
            {
              label: t("agents.info.service_version"),
              value: service.service_version,
            },
            {
              label: t("agents.info.cli_version"),
              value: overview.cli.version,
            },
            {
              label: t("agents.info.path"),
              value: overview.cli.path,
              copy: overview.cli.path,
            },
            {
              label: t("agents.info.data_dir"),
              value: overview.data_dir,
              copy: overview.data_dir,
            },
          ]}
        />
        <div className="flex flex-wrap gap-2">
          <Button onClick={onSetPath}>{t("agents.set_path")}</Button>
          <Button onClick={() => void openFolder()}>
            {t("agents.open_data")}
          </Button>
        </div>
      </InspectorSection>
      <InspectorSection title={t("agents.diagnostics")}>
        {manager?.agent_start_error && (
          <div className="flex flex-col gap-1">
            <p>{t("agents.service.start_error")}</p>
            <Technical lines={[manager.agent_start_error]} />
          </div>
        )}
        {service.last_error && (
          <div className="flex flex-col gap-1">
            <p className="text-text-secondary">
              {t("agents.service.last_error")}
            </p>
            <Technical lines={[service.last_error]} />
          </div>
        )}
        <div>
          <Button busy={isCopying} onClick={() => void copyDiagnostics()}>
            {t("agents.diagnostics.copy")}
          </Button>
        </div>
      </InspectorSection>
      {sample && (
        <InspectorSection title={t("agents.custom.title")}>
          <p className="text-text-secondary">{t("agents.custom.body")}</p>
          <pre className="max-h-52 overflow-auto whitespace-pre-wrap rounded-md bg-hover px-3 py-2 font-mono text-xs [overflow-wrap:anywhere]">
            {sample.copy_json}
          </pre>
          <div>
            <CopyAction
              text={sample.copy_json}
              label={t("agents.copy_config")}
            />
          </div>
        </InspectorSection>
      )}
    </Inspector>
  );
}

function messageOf(reason: unknown, fallback: string): string {
  const message = (reason as { message?: unknown } | null)?.message;
  return typeof message === "string" && message ? message : fallback;
}
