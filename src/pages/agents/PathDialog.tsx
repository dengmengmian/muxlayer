import { useState } from "react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import { Button, Dialog } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useAgentGateway } from "@/store/agentGateway";
import { agentErrorText } from "./model";

export interface PathTarget {
  /// 为空时改的是 agentgate-serve 自己。
  agentId: string | null;
  name: string;
  path: string;
  isCustom: boolean;
}

/// 自动找不到时手动指定程序位置；也能改回自动查找。
export function PathDialog({
  target,
  onClose,
}: {
  target: PathTarget;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const detect = useAgentGateway((s) => s.detect);
  const [path, setPath] = useState(target.path);
  const [isBusy, setBusy] = useState(false);
  const [error, setError] = useState<api.AppError | null>(null);

  const save = async (next: string | null) => {
    if (isBusy) return;
    setBusy(true);
    setError(null);
    try {
      const needsRestart = target.agentId
        ? (await api.setAgentGatewayAgentPath(target.agentId, next))
            .requires_service_restart
        : await api.setAgentGatewayServePath(next).then(() => false);
      toast(
        needsRestart ? "warning" : "success",
        t(needsRestart ? "agents.service.restart_needed" : "agents.path.saved")
      );
      onClose();
      await detect();
    } catch (reason) {
      setError(reason as api.AppError);
      setBusy(false);
    }
  };

  return (
    <Dialog
      open
      title={t("agents.path.title", { name: target.name })}
      onClose={onClose}
      locked={isBusy}
      footer={
        <>
          {target.isCustom && (
            <Button
              kind="ghost"
              disabled={isBusy}
              onClick={() => void save(null)}
            >
              {t("agents.path.auto")}
            </Button>
          )}
          <Button onClick={onClose} disabled={isBusy}>
            {t("ui.cancel")}
          </Button>
          <Button
            kind="primary"
            busy={isBusy}
            disabled={!path.trim()}
            onClick={() => void save(path.trim())}
          >
            {t("agents.path.save")}
          </Button>
        </>
      }
    >
      <label className="flex flex-col gap-1.5">
        <span className="text-text-secondary">{t("agents.path.label")}</span>
        <input
          className="form-input"
          spellCheck={false}
          value={path}
          onChange={(event) => setPath(event.target.value)}
        />
      </label>
      {error && (
        <p role="alert" className="text-error">
          {agentErrorText(error, t)}
        </p>
      )}
    </Dialog>
  );
}
