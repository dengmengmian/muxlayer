import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, screen, waitFor } from "@testing-library/react";

vi.mock("@/lib/api");

import * as api from "@/lib/api";
import { renderWithProviders } from "@/components/test-utils";
import { Sessions } from "./Sessions";
import type {
  HistoryMessage,
  LiveSessionView,
  ScanReport,
  SessionCapabilities,
  SessionListItem,
  SessionListPage,
  SessionReadPage,
} from "@/lib/api";

const capabilities: SessionCapabilities = {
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

function item(overrides: Partial<SessionListItem> = {}): SessionListItem {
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

function scan(overrides: Partial<ScanReport> = {}): ScanReport {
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

function page(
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

function message(overrides: Partial<HistoryMessage> = {}): HistoryMessage {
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

function read(overrides: Partial<SessionReadPage> = {}): SessionReadPage {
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

describe("Sessions", () => {
  beforeEach(() => {
    localStorage.setItem("agentgate_locale", "en");
    vi.mocked(api.sessionRefresh).mockReset();
    vi.mocked(api.sessionProjects).mockReset();
    vi.mocked(api.sessionList).mockReset();
    vi.mocked(api.sessionRead).mockReset();
    vi.mocked(api.sessionRefresh).mockResolvedValue(scan());
    vi.mocked(api.sessionProjects).mockResolvedValue([
      "/work/app",
      "/work/other",
    ]);
    vi.mocked(api.sessionList).mockResolvedValue(page([]));
    vi.mocked(api.sessionRead).mockResolvedValue(read());
    vi.mocked(api.sessionLevelerProbe).mockReset();
    vi.mocked(api.sessionLevelerAttach).mockReset();
    vi.mocked(api.sessionLevelerView).mockReset();
    vi.mocked(api.sessionLevelerProbe).mockResolvedValue([]);
    vi.mocked(api.sessionLevelerView).mockResolvedValue(null);
    vi.mocked(api.sessionLevelerAttach).mockRejectedValue({
      code: "LEVELER_RUNTIME_OFFLINE",
      message: "offline",
    });
  });

  it("does not turn a not-yet-indexed live session into a page error", async () => {
    vi.mocked(api.sessionList).mockResolvedValue(
      page([
        item({
          agent: "codeleveler",
          native_session_id: "lvl",
          title: "Leveler goal",
          namespace: "a",
        }),
      ])
    );
    vi.mocked(api.sessionRead).mockRejectedValue({
      code: "NOT_FOUND",
      message: "session 'lvl' not found",
    });
    renderWithProviders(<Sessions />);
    fireEvent.click(
      await screen.findByRole("button", { name: /Leveler goal/ })
    );
    await waitFor(() => expect(api.sessionRead).toHaveBeenCalled());
    expect(screen.queryByText("session 'lvl' not found")).toBeNull();
  });

  it("shows three agents in one list and no execution controls", async () => {
    vi.mocked(api.sessionList).mockResolvedValue(
      page([
        item({
          agent: "codeleveler",
          native_session_id: "lvl",
          title: "Leveler goal",
          namespace: "a",
        }),
        item({
          agent: "claude-code",
          native_session_id: "cl",
          title: "Claude task",
          namespace: "b",
        }),
        item({
          agent: "codex",
          native_session_id: "cx",
          title: "Codex thread",
          namespace: "c",
        }),
      ])
    );
    renderWithProviders(<Sessions />);
    expect(
      await screen.findByRole("button", { name: /Leveler goal/ })
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: /Claude task/ })
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: /Codex thread/ })
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", {
        name: /send|resume|approve|interrupt|steer/i,
      })
    ).toBeNull();
  });

  it("filters by agent, project, and search through the same list", async () => {
    renderWithProviders(<Sessions />);
    await screen.findByText("No sessions yet");
    vi.mocked(api.sessionList).mockClear();
    fireEvent.click(screen.getByRole("button", { name: "CodeLeveler" }));
    await waitFor(() =>
      expect(api.sessionList).toHaveBeenCalledWith(
        expect.objectContaining({ agent: "codeleveler" })
      )
    );
    fireEvent.change(screen.getByLabelText("Project"), {
      target: { value: "/work/other" },
    });
    await waitFor(() =>
      expect(api.sessionList).toHaveBeenCalledWith(
        expect.objectContaining({ project: "/work/other" })
      )
    );
    fireEvent.change(screen.getByPlaceholderText("Search title or summary"), {
      target: { value: "deploy" },
    });
    await waitFor(
      () =>
        expect(api.sessionList).toHaveBeenCalledWith(
          expect.objectContaining({ search: "deploy" })
        ),
      { timeout: 1500 }
    );
  });

  it("reads history, keeps tools collapsed, and loads earlier messages", async () => {
    vi.mocked(api.sessionList).mockResolvedValue(page([item()]));
    vi.mocked(api.sessionRead)
      .mockResolvedValueOnce(read())
      .mockResolvedValueOnce(
        read({
          older_cursor: null,
          messages: [message({ id: "m0", text: "earlier question" })],
        })
      );
    renderWithProviders(<Sessions />);
    fireEvent.click(
      await screen.findByRole("button", { name: /Fix the parser/ })
    );
    expect(await screen.findByText("please fix")).toBeInTheDocument();
    expect(screen.getByText("done")).toBeInTheDocument();
    expect(screen.getByText(/native-1/)).toBeInTheDocument();
    const details = document.querySelector("details");
    expect(details).not.toBeNull();
    expect(details?.hasAttribute("open")).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Load earlier" }));
    expect(await screen.findByText("earlier question")).toBeInTheDocument();
    expect(screen.getByText("please fix")).toBeInTheDocument();
  });

  it("does not present a recorded running status as a live process", async () => {
    vi.mocked(api.sessionList).mockResolvedValue(
      page([
        item({
          native_history_status: "running",
          runtime_status: "unknown",
          runtime_verified: false,
        }),
      ])
    );
    renderWithProviders(<Sessions />);
    expect(
      await screen.findByText(/Recorded status: running/)
    ).toBeInTheDocument();
    expect(screen.queryByTestId("live-running")).toBeNull();
  });

  it("shows a live badge only when runtime was verified", async () => {
    vi.mocked(api.sessionList).mockResolvedValue(
      page([
        item({
          native_history_status: "running",
          runtime_status: "running",
          runtime_verified: true,
        }),
      ])
    );
    renderWithProviders(<Sessions />);
    expect(await screen.findByTestId("live-running")).toBeInTheDocument();
  });

  it("treats an unreadable source as an error instead of an empty library", async () => {
    vi.mocked(api.sessionList).mockResolvedValue(
      page([], {
        source_errors: [
          {
            agent: "codeleveler",
            path: "/tmp/bad/sessions.db",
            availability: "unreadable",
            message: "file is not a database",
          },
        ],
        scan: scan({
          status: "completed_with_errors",
          source_errors: [
            {
              agent: "codeleveler",
              path: "/tmp/bad/sessions.db",
              availability: "unreadable",
              message: "file is not a database",
            },
          ],
        }),
      })
    );
    renderWithProviders(<Sessions />);
    expect(
      (await screen.findAllByText("Some history could not be read")).length
    ).toBeGreaterThan(0);
    expect(screen.queryByText("No sessions yet")).toBeNull();
    expect(screen.getByText(/file is not a database/)).toBeInTheDocument();
  });

  it("keeps a missing agent install as a quiet note", async () => {
    vi.mocked(api.sessionList).mockResolvedValue(
      page([], {
        scan: scan({
          agents: [
            {
              agent: "claude-code",
              availability: "absent",
              root: "",
              message: "projects directory is not present",
            },
          ],
        }),
      })
    );
    renderWithProviders(<Sessions />);
    expect(await screen.findByText("No sessions yet")).toBeInTheDocument();
    expect(
      screen.getByText("Claude Code history directory is not present.")
    ).toBeInTheDocument();
    expect(screen.queryByText("Some history could not be read")).toBeNull();
  });

  function liveView(overrides: Partial<LiveSessionView> = {}): LiveSessionView {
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

  it("attaches a codeleveler session and does not attach codex", async () => {
    vi.mocked(api.sessionLevelerAttach).mockResolvedValue(liveView());
    vi.mocked(api.sessionList).mockResolvedValue(
      page([
        item({
          agent: "codeleveler",
          native_session_id: "lvl",
          title: "Leveler goal",
          namespace: "a",
        }),
        item({
          agent: "codex",
          native_session_id: "cx",
          title: "Codex thread",
          namespace: "c",
          capabilities: {
            ...capabilities,
            muxlayer_attach: true,
            muxlayer_submit: true,
            muxlayer_interrupt: true,
          },
        }),
      ])
    );
    renderWithProviders(<Sessions />);
    fireEvent.click(
      await screen.findByRole("button", { name: /Leveler goal/ })
    );
    expect(await screen.findByText(/partial answer/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Stop" })).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Add to this task" })
    ).toBeInTheDocument();
    expect(api.sessionLevelerAttach).toHaveBeenCalledWith(
      expect.objectContaining({
        agent: "codeleveler",
        native_session_id: "lvl",
      })
    );
    fireEvent.click(screen.getByRole("button", { name: /Codex thread/ }));
    await waitFor(() =>
      expect(api.sessionRead).toHaveBeenCalledWith(
        expect.objectContaining({ agent: "codex" })
      )
    );
    expect(
      vi
        .mocked(api.sessionLevelerAttach)
        .mock.calls.every((call) => call[0].agent === "codeleveler")
    ).toBe(true);
    expect(screen.queryByRole("button", { name: "Stop" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Send" })).toBeNull();
  });

  it("clears the draft and previous live view when switching sessions", async () => {
    const viewA = liveView({
      native_session_id: "lvl-a",
      namespace: "a",
      turn_running: false,
      messages: [
        {
          key: "a",
          role: "assistant",
          kind: "text",
          text: "answer A",
          tool_name: "",
          tool_detail: "",
          streaming: false,
        },
      ],
    });
    const viewB = liveView({
      native_session_id: "lvl-b",
      namespace: "b",
      turn_running: false,
      messages: [
        {
          key: "b",
          role: "assistant",
          kind: "text",
          text: "answer B",
          tool_name: "",
          tool_detail: "",
          streaming: false,
        },
      ],
    });
    vi.mocked(api.sessionLevelerAttach).mockImplementation(async (ref) =>
      ref.native_session_id === "lvl-a" ? viewA : viewB
    );
    vi.mocked(api.sessionRead).mockRejectedValue({
      code: "NOT_FOUND",
      message: "not indexed",
    });
    vi.mocked(api.sessionList).mockResolvedValue(
      page([
        item({
          agent: "codeleveler",
          native_session_id: "lvl-a",
          title: "Goal A",
          namespace: "a",
        }),
        item({
          agent: "codeleveler",
          native_session_id: "lvl-b",
          title: "Goal B",
          namespace: "b",
        }),
      ])
    );
    renderWithProviders(<Sessions />);
    fireEvent.click(await screen.findByRole("button", { name: /Goal A/ }));
    expect(await screen.findByText("answer A")).toBeInTheDocument();
    const composer = document.querySelector("textarea");
    if (!composer) throw new Error("composer is missing");
    fireEvent.change(composer, { target: { value: "draft for A" } });

    fireEvent.click(screen.getByRole("button", { name: /Goal B/ }));
    expect(await screen.findByText("answer B")).toBeInTheDocument();
    expect(document.querySelector("textarea")).toHaveValue("");
    expect(screen.queryByText("answer A")).toBeNull();
  });

  it("keeps the draft when a send is rejected", async () => {
    vi.mocked(api.sessionLevelerAttach).mockResolvedValue(
      liveView({ turn_running: false })
    );
    vi.mocked(api.sessionLevelerSend).mockRejectedValue({
      code: "LEVELER_CONFLICT",
      message: "version conflict",
    });
    vi.mocked(api.sessionList).mockResolvedValue(
      page([
        item({
          agent: "codeleveler",
          native_session_id: "lvl",
          title: "Leveler goal",
          namespace: "a",
        }),
      ])
    );
    renderWithProviders(<Sessions />);
    fireEvent.click(
      await screen.findByRole("button", { name: /Leveler goal/ })
    );
    await screen.findByRole("button", { name: "Send" });
    const composer = document.querySelector("textarea");
    if (!composer) throw new Error("composer is missing");
    fireEvent.change(composer, { target: { value: "keep me" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    expect(await screen.findByText("version conflict")).toBeInTheDocument();
    expect(composer).toHaveValue("keep me");
  });

  it("refreshes from the button without adding a second session list", async () => {
    renderWithProviders(<Sessions />);
    await screen.findByText("No sessions yet");
    const calls = vi.mocked(api.sessionRefresh).mock.calls.length;
    fireEvent.click(screen.getByRole("button", { name: "Refresh" }));
    await waitFor(() =>
      expect(vi.mocked(api.sessionRefresh).mock.calls.length).toBeGreaterThan(
        calls
      )
    );
  });
});
