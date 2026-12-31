import type { AppError } from "@/lib/api";
import type {
  AgentGatewayAgentStatus,
  GatewayManagerStatus,
  TaskState,
  TaskSummary,
} from "@/lib/bindings";
import type { Tone } from "@/components/ui";
import type { AgentTest } from "@/store/agentGateway";

type Translate = (
  key: string,
  values?: Record<string, string | number>
) => string;

const INSTALL_GUIDE: Record<string, string> = {
  "codex-native": "https://developers.openai.com/codex/cli/",
  "claude-code": "https://docs.anthropic.com/en/docs/claude-code",
};
export const installGuide = (agentId: string) => INSTALL_GUIDE[agentId];

const KNOWN_ERRORS = new Set([
  "AGENT_GATEWAY_MCP_CONFLICT",
  "AGENT_GATEWAY_MCP_WRITE_FAILED",
  "AGENT_GATEWAY_CLIENT_NOT_INSTALLED",
  "AGENT_GATEWAY_CLI_NOT_FOUND",
  "AGENT_GATEWAY_PATH_INVALID",
  "AGENT_GATEWAY_AGENT_NOT_FOUND",
  "AGENT_GATEWAY_AGENT_UNAVAILABLE",
  "AGENT_GATEWAY_SERVICE_START_FAILED",
  "AGENT_GATEWAY_SERVICE_STOP_FAILED",
  "AGENT_GATEWAY_SERVICE_NOT_RUNNING",
  "AGENT_GATEWAY_TEST_FAILED",
  "AGENT_GATEWAY_MANIFEST_INVALID",
  "AGENT_GATEWAY_REGISTRY_ERROR",
  "AGENT_GATEWAY_CONFIG_UNREADABLE",
]);

/// 只认错误码；认不出的直接给后端原文，不去猜里面的文字。
export function agentErrorText(error: AppError, t: Translate): string {
  return KNOWN_ERRORS.has(error.code)
    ? t(`agents.err.${error.code}`)
    : error.message;
}

/// 这些错误的具体原因在后端原文里，要让用户看得到。
const HAS_REASON = new Set([
  "AGENT_GATEWAY_SERVICE_START_FAILED",
  "AGENT_GATEWAY_SERVICE_STOP_FAILED",
  "AGENT_GATEWAY_MCP_WRITE_FAILED",
  "AGENT_GATEWAY_TEST_FAILED",
]);

export function agentErrorWithReason(error: AppError, t: Translate): string {
  const text = agentErrorText(error, t);
  return HAS_REASON.has(error.code) && error.message
    ? `${text} ${error.message}`
    : text;
}

export interface Status {
  tone: Tone;
  /// 文案键。
  key: string;
}

/// 检测到只能说明可以试；真跑通过一次才给绿色「已验证」。
const AGENT_TONE: Record<string, Tone> = {
  available: "warn",
  unverified: "warn",
  not_configured: "warn",
  not_executable: "bad",
  error: "bad",
  disabled: "neutral",
  untrusted: "warn",
  degraded: "warn",
  auth_required: "warn",
  unsupported_version: "bad",
  unsupported_platform: "bad",
  missing_dependency: "bad",
  unknown: "neutral",
};

export const hasPassed = (test: AgentTest | undefined) =>
  test?.status === "done" && test.result.success;

/// 真跑过一次的结果，比检测出来的更可信，所以优先显示。
export function agentStatus(
  agent: AgentGatewayAgentStatus,
  test: AgentTest | undefined
): Status {
  // 已禁用的 Agent 即使上次测试通过也不能显示成“已验证可用”。
  if (!agent.enabled) return { tone: "neutral", key: "agents.agent.disabled" };
  if (test?.status === "running") {
    return { tone: "neutral", key: "agents.agent.testing" };
  }
  if (hasPassed(test)) return { tone: "live", key: "agents.agent.test_passed" };
  if (test) return { tone: "bad", key: "agents.agent.test_failed" };
  return {
    tone: AGENT_TONE[agent.state] ?? "neutral",
    key: `agents.agent.${agent.state}`,
  };
}

export function isReady(
  agent: AgentGatewayAgentStatus,
  test: AgentTest | undefined
): boolean {
  if (test && test.status !== "running") return hasPassed(test);
  return agent.state === "available" && agent.available !== false;
}

export function serviceStatus(
  manager: GatewayManagerStatus | null,
  error: string | null
): Status {
  if (!manager) {
    return error
      ? { tone: "bad", key: "agents.service.unreadable" }
      : { tone: "neutral", key: "agents.service.unknown" };
  }
  if (manager.agent.running) {
    return { tone: "live", key: "agents.service.running" };
  }
  if (manager.agent_starting) {
    return { tone: "neutral", key: "agents.service.starting" };
  }
  if (manager.agent.error || manager.agent_start_error) {
    return { tone: "bad", key: "agents.service.error" };
  }
  return { tone: "neutral", key: "agents.service.stopped" };
}

const TASK_TONE: Record<TaskState, Tone> = {
  queued: "neutral",
  running: "live",
  completed: "neutral",
  failed: "bad",
  cancelled: "neutral",
  interrupted: "warn",
  waiting_approval: "warn",
};

type TaskLike = Pick<TaskSummary, "state" | "cancel_requested" | "error">;

export const isActive = (state: TaskState) =>
  state === "queued" || state === "running" || state === "waiting_approval";

export function taskStatus(task: TaskLike): Status {
  if (isActive(task.state) && task.cancel_requested) {
    return { tone: "warn", key: "agents.task.cancelling" };
  }
  if (task.error?.timed_out)
    return { tone: "bad", key: "agents.task.timed_out" };
  return { tone: TASK_TONE[task.state], key: `agents.task.${task.state}` };
}

const TASK_ERRORS = new Set([
  "busy",
  "adapter",
  "protocol",
  "process_exited",
  "storage",
  "unsupported_permission",
  "permission_denied",
  "workspace_busy",
  "budget_exceeded",
  "recursion_detected",
  "approval_expired",
  "task_cancelled",
]);

export function taskErrorKey(error: NonNullable<TaskSummary["error"]>): string {
  if (error.timed_out) return "agents.task_err.timed_out";
  return `agents.task_err.${TASK_ERRORS.has(error.code) ? error.code : "other"}`;
}

/// 跑了多久（毫秒）。还没开始跑的为空。
export function taskDuration(
  task: Pick<TaskSummary, "started_at" | "finished_at">,
  now: number
): number | null {
  if (!task.started_at) return null;
  const end = task.finished_at ? Date.parse(task.finished_at) : now;
  return Math.max(0, end - Date.parse(task.started_at));
}

export const TASK_FILTERS = {
  all: [],
  active: ["queued", "running", "waiting_approval"],
  done: ["completed"],
  unfinished: ["failed", "cancelled", "interrupted"],
} as const satisfies Record<string, readonly TaskState[]>;
export type TaskFilter = keyof typeof TASK_FILTERS;
