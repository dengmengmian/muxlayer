// 会话页测试共用的数据。只给测试引用，不进产品。
import type {
  HistoryMessage,
  LiveSessionView,
  ScanReport,
  SessionCapabilities,
  SessionListItem,
  SessionListPage,
  SessionReadPage,
} from "@/lib/api";
import type { SessionOperation } from "@/lib/bindings";

export const capabilities: SessionCapabilities = {
  discover: true,
  read_history: true,
  native_resume_supported: true,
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

export function item(
  overrides: Partial<SessionListItem> = {}
): SessionListItem {
  return {
    device_id: "dev",
    agent: "codex",
    native_session_id: "native-1",
    namespace: "ns",
    title: "Fix the parser",
    title_source: "first_user",
    project: "/work/app",
    cwd: "/work/app",
    created_at: "2026-04-01T00:00:00Z",
    updated_at: "2026-04-02T00:00:00Z",
    last_message_summary: "parser summary",
    read_status: "readable",
    source_availability: "available",
    last_error: null,
    native_history_status: "completed",
    native_status_source: "event_msg",
    runtime_status: "unknown",
    runtime_verified: false,
    conflict: false,
    source_path: "/tmp/rollout.jsonl",
    message_count: 2,
    bad_line_count: 0,
    capabilities,
    attention: [],
    resume_command: null,
    ...overrides,
  };
}

export function scan(overrides: Partial<ScanReport> = {}): ScanReport {
  return {
    status: "completed",
    previous_status: null,
    started_at: null,
    finished_at: null,
    sessions_seen: 1,
    source_errors: [],
    agents: [],
    ...overrides,
  };
}

export function page(
  items: SessionListItem[],
  overrides: Partial<SessionListPage> = {}
): SessionListPage {
  return {
    device_id: "dev",
    items,
    next_cursor: null,
    sort: "updated_at_desc",
    attention: [],
    attention_total: 0,
    scan: scan({ sessions_seen: items.length }),
    source_errors: [],
    ...overrides,
  };
}

export function message(
  overrides: Partial<HistoryMessage> = {}
): HistoryMessage {
  return {
    id: "m1",
    role: "user",
    kind: "text",
    text: "please fix",
    text_truncated: false,
    tool_name: null,
    tool_detail: null,
    tool_detail_truncated: false,
    created_at: "2026-04-02T00:00:00Z",
    auxiliary: false,
    ...overrides,
  };
}

export function read(
  overrides: Partial<SessionReadPage> = {}
): SessionReadPage {
  return {
    device_id: "dev",
    agent: "codex",
    native_session_id: "native-1",
    namespace: "ns",
    messages: [
      message(),
      message({
        id: "m2",
        role: "assistant",
        text: "done",
        tool_name: "edit",
        tool_detail: "diff body",
      }),
    ],
    older_cursor: "older-1",
    read_status: "readable",
    source_availability: "available",
    error: null,
    native_history_status: "completed",
    native_status_source: "event_msg",
    runtime_status: "unknown",
    runtime_verified: false,
    ...overrides,
  };
}

export function liveView(
  overrides: Partial<LiveSessionView> = {}
): LiveSessionView {
  return {
    agent: "codeleveler",
    native_session_id: "lvl",
    namespace: "a",
    project: "/work/app",
    socket: "/tmp/leveler.sock",
    generation: 1,
    connection: "synced",
    reconnect_attempt: 0,
    reconnect_limit: 8,
    connection_error: "",
    runtime_online: true,
    accepting_work: true,
    runtime_capabilities: [],
    runtime_id: "rt",
    runtime_pid: 1,
    turn_running: true,
    native_status: "running",
    task_terminal: "",
    goal: "ship it",
    plan_steps: [],
    messages: [
      {
        key: "m",
        role: "assistant",
        kind: "text",
        text: "partial answer",
        tool_name: "",
        tool_detail: "",
        streaming: true,
      },
    ],
    approval: null,
    clarification: null,
    background: [],
    omitted_turns: 0,
    missed_deltas: false,
    restarted: false,
    resumable_task: false,
    last_sequence: 1,
    has_sequence: true,
    capabilities,
    unresolved_operations: [],
    ...overrides,
  };
}

export function levelerItem(
  overrides: Partial<SessionListItem> = {}
): SessionListItem {
  return item({
    agent: "codeleveler",
    native_session_id: "lvl",
    namespace: "a",
    title: "Leveler goal",
    ...overrides,
  });
}

export function operation(
  overrides: Partial<SessionOperation> = {}
): SessionOperation {
  return {
    operation_id: "op-1",
    kind: "send",
    state: "unknown",
    generation: 1,
    error_code: null,
    acknowledged: false,
    submitted_at: "2026-04-02T00:00:00Z",
    updated_at: "2026-04-02T00:00:00Z",
    ...overrides,
  };
}
