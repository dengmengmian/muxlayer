import type { AppError } from "@/lib/api";
import type {
  LiveClarification,
  LiveQuestion,
  SessionAttention,
  SessionCapabilities,
  SessionListItem,
  SessionOperation,
  SessionRef,
} from "@/lib/bindings";

export const CODELEVELER = "codeleveler";
export const AGENT_IDS = [CODELEVELER, "claude-code", "codex"] as const;

export type SessionIdentity = Pick<
  SessionListItem,
  "agent" | "native_session_id" | "namespace"
>;

export function sessionKey(session: SessionIdentity): string {
  return [session.agent, session.native_session_id, session.namespace].join(
    "\u0000"
  );
}

export function sessionRef(
  item: SessionIdentity & Pick<SessionListItem, "project">,
  generation?: number
): SessionRef {
  return {
    agent: item.agent,
    native_session_id: item.native_session_id,
    namespace: item.namespace,
    project: item.project,
    generation: generation ?? null,
  };
}

/// 选中的会话写在网址里，刷新和深链都能还原。
export function identityFromParams(
  params: URLSearchParams
): SessionIdentity | null {
  const agent = params.get("agent");
  const namespace = params.get("ns");
  const id = params.get("id");
  if (!agent || namespace === null || id === null) return null;
  return { agent, native_session_id: id, namespace };
}

export function paramsForIdentity(
  session: SessionIdentity
): Record<string, string> {
  return {
    agent: session.agent,
    id: session.native_session_id,
    ns: session.namespace,
  };
}

/// 新建会话的结果未知时，后端没有会话编号可给，编号是空的。
export function isUnknownCreation(session: SessionIdentity): boolean {
  return session.native_session_id === "";
}

const NO_CAPABILITIES: SessionCapabilities = {
  discover: false,
  read_history: false,
  native_resume_supported: false,
  muxlayer_resume: false,
  muxlayer_reconnect: false,
  muxlayer_open: false,
  muxlayer_attach: false,
  muxlayer_submit: false,
  muxlayer_steer: false,
  muxlayer_interrupt: false,
  muxlayer_approval: false,
  muxlayer_clarification: false,
};

/// 索引里还没有的会话（刚新建，或新建结果未知）先用身份占位，索引到了就换成真的。
export function placeholderItem(
  identity: SessionIdentity,
  fields: Partial<SessionListItem> = {}
): SessionListItem {
  return {
    ...identity,
    device_id: "",
    title: "",
    title_source: "unknown",
    project: "",
    cwd: "",
    created_at: null,
    updated_at: null,
    last_message_summary: null,
    read_status: "unknown",
    source_availability: "unknown",
    last_error: null,
    native_history_status: "unknown",
    native_status_source: "none",
    runtime_status: "unknown",
    runtime_verified: false,
    conflict: false,
    source_path: "",
    message_count: 0,
    bad_line_count: 0,
    capabilities: NO_CAPABILITIES,
    attention: [],
    resume_command: null,
    ...fields,
  };
}

export interface SessionGroups {
  waiting: SessionListItem[];
  working: SessionListItem[];
  history: SessionListItem[];
}

const WORKING = new Set(["running", "reconnecting"]);

/// 等用户处理的排最前，而且不受筛选和分页影响；其余保持后端给的顺序。
export function groupSessions(
  items: readonly SessionListItem[],
  attention: readonly SessionAttention[],
  found: ReadonlyMap<string, SessionListItem>
): SessionGroups {
  const byKey = new Map(items.map((item) => [sessionKey(item), item]));
  const waiting = attention.map((entry) => {
    const key = sessionKey(entry);
    const item = byKey.get(key) ?? found.get(key) ?? placeholderItem(entry);
    return { ...item, attention: entry.reasons };
  });
  const waitingKeys = new Set(waiting.map(sessionKey));
  const rest = items.filter((item) => !waitingKeys.has(sessionKey(item)));
  const isWorking = (item: SessionListItem) =>
    item.runtime_verified && WORKING.has(item.runtime_status);
  return {
    waiting,
    working: rest.filter(isWorking),
    history: rest.filter((item) => !isWorking(item)),
  };
}

/// 刷新第一页，同时保住用户已经往下翻出来的部分。
export function mergeFirstPage(
  current: readonly SessionListItem[],
  firstPage: readonly SessionListItem[],
  pageSize: number
): SessionListItem[] {
  if (current.length <= pageSize) return [...firstPage];
  const fresh = new Set(firstPage.map(sessionKey));
  return [
    ...firstPage,
    ...current.filter((item) => !fresh.has(sessionKey(item))),
  ];
}

const CONTROL_ERRORS = new Set([
  "LEVELER_UNSUPPORTED",
  "LEVELER_RUNTIME_OFFLINE",
  "LEVELER_SESSION_MISSING",
  "LEVELER_OUTCOME_UNKNOWN",
  "LEVELER_CONFLICT",
  "LEVELER_REJECTED",
  "LEVELER_LAUNCH",
  "LEVELER_PROTOCOL",
  "LEVELER_STALE_GENERATION",
  "LEVELER_NOT_ACCEPTING",
  "LEVELER_ANSWER_MISSING",
  "LEVELER_CONFIRMATION_REQUIRED",
  "LEVELER_ALREADY_FAILED",
  "LEVELER_LEDGER",
]);

/// 这些只靠错误码说不清原因，要把后端给的原文也带上。
const NEEDS_DETAIL = new Set([
  "LEVELER_CONFLICT",
  "LEVELER_REJECTED",
  "LEVELER_LAUNCH",
  "LEVELER_PROTOCOL",
  "LEVELER_LEDGER",
]);

export function isOutcomeUnknown(error: AppError): boolean {
  return error.code === "LEVELER_OUTCOME_UNKNOWN";
}

/// 后端明确说没有执行。认不出的错误一律当成「可能执行了」，沿用原编号。
export function isDefinitelyNotExecuted(error: AppError): boolean {
  return CONTROL_ERRORS.has(error.code) && !isOutcomeUnknown(error);
}

export function controlErrorText(
  error: AppError,
  t: (key: string) => string
): string {
  if (!CONTROL_ERRORS.has(error.code)) return error.message;
  const text = t(`sess.err.${error.code}`);
  return NEEDS_DETAIL.has(error.code) && error.message
    ? `${text} ${error.message}`
    : text;
}

/// 后端返回的没答的题号，从 0 开始。
export function missingQuestions(error: AppError): number[] {
  if (error.code !== "LEVELER_ANSWER_MISSING" || !error.detail) return [];
  try {
    const detail = JSON.parse(error.detail) as { questions?: unknown };
    return Array.isArray(detail.questions)
      ? detail.questions.filter((n): n is number => Number.isInteger(n))
      : [];
  } catch {
    return [];
  }
}

/// 老版本只给一个问题，没有分题；统一成分题的样子，回答的顺序就是题目的顺序。
export function questionsOf(clarification: LiveClarification): LiveQuestion[] {
  if (clarification.questions.length > 0) return clarification.questions;
  return [
    {
      header: "",
      question: clarification.question,
      kind: "single",
      options: clarification.options,
      allow_other: true,
    },
  ];
}

export function unresolvedOf(
  operations: readonly SessionOperation[]
): SessionOperation[] {
  return operations.filter(
    (operation) => operation.state === "unknown" && !operation.acknowledged
  );
}

export function projectName(path: string): string {
  return path.split(/[\\/]/).filter(Boolean).pop() ?? path;
}
