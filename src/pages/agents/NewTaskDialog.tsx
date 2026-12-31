import { useState } from "react";
import * as api from "@/lib/api";
import { toast } from "@/components/common/Toast";
import { Button, Dialog, Notice } from "@/components/ui";
import { useI18n } from "@/lib/i18n";
import type {
  AgentGatewayAgentStatus,
  AgentGatewayTaskDetail,
} from "@/lib/bindings";
import { agentErrorText } from "./model";

const FIELD =
  "w-full rounded-md border border-border bg-input px-2.5 py-1.5 text-sm";
const LABEL = "text-xs font-medium text-text-secondary";

/// Desktop 新建任务：按 Agent 真实 capability 动态展示权限 / Worktree / 模型选项。
export function NewTaskDialog({
  agents,
  onCreated,
  onClose,
}: {
  agents: AgentGatewayAgentStatus[];
  onCreated: (task: AgentGatewayTaskDetail, agentId: string) => void;
  onClose: () => void;
}) {
  const { t } = useI18n();
  const ready = agents.filter(
    (agent) => agent.enabled && agent.capabilities.includes("run")
  );
  const [agentId, setAgentId] = useState(ready[0]?.id ?? "");
  const agent = ready.find((item) => item.id === agentId) ?? ready[0];
  const canWrite = agent?.capabilities.includes("workspace_write") ?? false;
  const canPickModel = agent?.capabilities.includes("model_selection") ?? false;
  const canPickProvider =
    agent?.capabilities.includes("provider_selection") ?? false;
  const canPickEffort =
    agent?.capabilities.includes("reasoning_effort") ?? false;
  const [cwd, setCwd] = useState("");
  const [prompt, setPrompt] = useState("");
  const [permission, setPermission] = useState<"read_only" | "workspace_write">(
    "read_only"
  );
  const [workspaceMode, setWorkspaceMode] = useState<
    "current" | "isolated_worktree"
  >("current");
  const [model, setModel] = useState("");
  const [provider, setProvider] = useState("");
  const [effort, setEffort] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<api.AppError | null>(null);

  const chooseAgent = (id: string) => {
    setAgentId(id);
    const next = ready.find((item) => item.id === id);
    if (!next?.capabilities.includes("workspace_write")) {
      setPermission("read_only");
      setWorkspaceMode("current");
    }
  };

  const submit = async () => {
    if (!agent) return;
    if (!cwd.trim() || !prompt.trim()) {
      setError({
        code: "VALIDATION",
        message: t("agents.new_task.cwd"),
      });
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const created = await api.runAgentGatewayTask({
        agent: agent.id,
        cwd: cwd.trim(),
        prompt: prompt.trim(),
        permission,
        workspace_mode: workspaceMode,
        model: model.trim() || null,
        provider: provider.trim() || null,
        reasoning_effort: effort.trim() || null,
        profile: null,
        timeout_secs: null,
      });
      toast("success", t("agents.new_task.created"));
      onCreated(created, agent.id);
      onClose();
    } catch (reason) {
      setError(reason as api.AppError);
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open
      wide
      locked={busy}
      title={t("agents.new_task.title")}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose} disabled={busy}>
            {t("ui.cancel")}
          </Button>
          <Button
            kind="primary"
            busy={busy}
            disabled={!agent}
            onClick={() => void submit()}
          >
            {t("agents.new_task.submit")}
          </Button>
        </>
      }
    >
      {ready.length === 0 ? (
        <Notice tone="warn">{t("agents.none_detected")}</Notice>
      ) : (
        <div className="flex flex-col gap-3">
          <label className="flex flex-col gap-1">
            <span className={LABEL}>{t("agents.new_task.agent")}</span>
            <select
              className={FIELD}
              value={agent?.id ?? ""}
              onChange={(event) => chooseAgent(event.target.value)}
            >
              {ready.map((item) => (
                <option key={item.id} value={item.id}>
                  {item.name} ({item.id})
                </option>
              ))}
            </select>
          </label>
          <label className="flex flex-col gap-1">
            <span className={LABEL}>{t("agents.new_task.cwd")}</span>
            <input
              className={FIELD}
              spellCheck={false}
              value={cwd}
              onChange={(event) => setCwd(event.target.value)}
              placeholder="/path/to/repository"
            />
          </label>
          <label className="flex flex-col gap-1">
            <span className={LABEL}>{t("agents.new_task.prompt")}</span>
            <textarea
              className={`${FIELD} min-h-32`}
              value={prompt}
              onChange={(event) => setPrompt(event.target.value)}
            />
          </label>
          <div className="grid grid-cols-2 gap-3">
            <label className="flex flex-col gap-1">
              <span className={LABEL}>{t("agents.new_task.permission")}</span>
              <select
                className={FIELD}
                value={permission}
                onChange={(event) => {
                  const next = event.target.value as
                    | "read_only"
                    | "workspace_write";
                  setPermission(next);
                  if (next !== "workspace_write") setWorkspaceMode("current");
                }}
              >
                <option value="read_only">
                  {t("agents.new_task.permission.read_only")}
                </option>
                {canWrite && (
                  <option value="workspace_write">
                    {t("agents.new_task.permission.workspace_write")}
                  </option>
                )}
              </select>
            </label>
            <label className="flex flex-col gap-1">
              <span className={LABEL}>
                {t("agents.new_task.workspace_mode")}
              </span>
              <select
                className={FIELD}
                value={workspaceMode}
                disabled={permission !== "workspace_write" || !canWrite}
                onChange={(event) =>
                  setWorkspaceMode(
                    event.target.value as "current" | "isolated_worktree"
                  )
                }
              >
                <option value="current">
                  {t("agents.new_task.workspace_mode.current")}
                </option>
                <option value="isolated_worktree">
                  {t("agents.new_task.workspace_mode.isolated_worktree")}
                </option>
              </select>
            </label>
          </div>
          <div className="grid grid-cols-3 gap-3">
            {canPickModel && (
              <label className="flex flex-col gap-1">
                <span className={LABEL}>{t("agents.new_task.model")}</span>
                <input
                  className={FIELD}
                  value={model}
                  spellCheck={false}
                  onChange={(event) => setModel(event.target.value)}
                />
              </label>
            )}
            {canPickProvider && (
              <label className="flex flex-col gap-1">
                <span className={LABEL}>{t("agents.new_task.provider")}</span>
                <input
                  className={FIELD}
                  value={provider}
                  spellCheck={false}
                  onChange={(event) => setProvider(event.target.value)}
                />
              </label>
            )}
            {canPickEffort && (
              <label className="flex flex-col gap-1">
                <span className={LABEL}>{t("agents.new_task.effort")}</span>
                <input
                  className={FIELD}
                  value={effort}
                  spellCheck={false}
                  onChange={(event) => setEffort(event.target.value)}
                />
              </label>
            )}
          </div>
          {error && (
            <p role="alert" className="text-error">
              {agentErrorText(error, t)}
            </p>
          )}
        </div>
      )}
    </Dialog>
  );
}
