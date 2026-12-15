import { useState, type ReactNode } from "react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import { Button, Dialog } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import { useAgentGateway } from "@/store/agentGateway";
import type { AgentGatewayStopOutcome } from "@/lib/bindings";
import { agentErrorWithReason } from "./model";

type Ending = "stop" | "restart";
const END = {
  stop: api.stopAgentGatewayService,
  restart: api.restartAgentGatewayService,
} as const;

export interface ServiceActions {
  busy: "start" | Ending | "auto-start" | null;
  start: () => Promise<void>;
  end: (ending: Ending) => Promise<void>;
  setAutoStart: (isOn: boolean) => Promise<void>;
}

/// 服务启停。先正常停；后端说有任务在跑才问用户，点头后才强制。
export function useService(): [ServiceActions, ReactNode] {
  const { t } = useI18n();
  const refreshManager = useAgentGateway((s) => s.refreshManager);
  const [busy, setBusy] = useState<ServiceActions["busy"]>(null);
  const [blocked, setBlocked] = useState<{
    ending: Ending;
    outcome: AgentGatewayStopOutcome;
  } | null>(null);

  const run = async (
    name: NonNullable<ServiceActions["busy"]>,
    command: () => Promise<void>
  ) => {
    if (busy) return;
    setBusy(name);
    try {
      await command();
    } catch (reason) {
      toast("error", agentErrorWithReason(reason as api.AppError, t));
    }
    await refreshManager();
    setBusy(null);
  };

  const end = (ending: Ending, force: boolean) =>
    run(ending, async () => {
      const outcome = await END[ending](force);
      if (!outcome.stopped) {
        setBlocked({ ending, outcome });
        return;
      }
      setBlocked(null);
      toast(
        "success",
        t(
          ending === "stop"
            ? "agents.service.stopped_done"
            : "agents.service.restarted"
        )
      );
    });

  const close = () => setBlocked(null);
  const dialog = blocked && (
    <Dialog
      open
      locked={busy !== null}
      title={t("agents.service.busy_title", {
        n: blocked.outcome.running_task_count,
      })}
      onClose={close}
      footer={
        <>
          <Button onClick={close} disabled={busy !== null} data-autofocus>
            {t("agents.task.keep")}
          </Button>
          <Button
            kind="danger-solid"
            busy={busy !== null}
            onClick={() => void end(blocked.ending, true)}
          >
            {t(`agents.service.force_${blocked.ending}`)}
          </Button>
        </>
      }
    >
      <p>{t(`agents.service.busy_${blocked.ending}`)}</p>
      <ul className="flex max-h-48 flex-col gap-1 overflow-y-auto font-mono text-xs">
        {blocked.outcome.running_task_ids.map((id) => (
          <li key={id} className="[overflow-wrap:anywhere]">
            {id}
          </li>
        ))}
      </ul>
    </Dialog>
  );

  return [
    {
      busy,
      start: () =>
        run("start", async () => {
          await api.startAgentGatewayService();
          toast("success", t("agents.service.started"));
        }),
      end: (ending) => end(ending, false),
      setAutoStart: (isOn) =>
        run("auto-start", async () => {
          await api.setAgentGatewayAutoStart(isOn);
        }),
    },
    dialog,
  ];
}
