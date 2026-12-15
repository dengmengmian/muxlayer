import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@/lib/api");

import * as api from "@/lib/api";
import type {
  LiveSessionView,
  SessionCapabilities,
  SessionListItem,
} from "@/lib/api";
import { renderWithProviders } from "@/components/test-utils";
import { useSessionDrafts } from "@/store/sessionDrafts";
import { Sessions } from "../Sessions";
import {
  capabilities,
  levelerItem,
  liveView,
  operation,
  page,
  read,
  scan,
} from "./fixtures";

const ROUTE = "/sessions?agent=codeleveler&id=lvl&ns=a";
const error = (code: string, detail?: string) => ({
  code,
  message: "raw text",
  detail,
});

function can(...fields: (keyof SessionCapabilities)[]): SessionCapabilities {
  return {
    ...capabilities,
    ...Object.fromEntries(fields.map((field) => [field, true])),
  };
}

async function open(
  live: LiveSessionView | null,
  session: SessionListItem = levelerItem()
) {
  vi.mocked(api.sessionList).mockResolvedValue(page([session]));
  vi.mocked(api.sessionLevelerView).mockResolvedValue(live);
  renderWithProviders(<Sessions />, { route: ROUTE });
  await screen.findByRole("heading", { level: 2, name: "Leveler goal" });
}

const idle = (overrides: Partial<LiveSessionView> = {}) =>
  liveView({
    turn_running: false,
    capabilities: can("muxlayer_submit"),
    ...overrides,
  });
const composer = () => screen.findByRole("textbox", { name: "Message" });
const button = (name: string | RegExp) => screen.findByRole("button", { name });

describe("Sessions control", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    localStorage.setItem("agentgate_locale", "en");
    localStorage.setItem("muxlayer_session_panel", "0");
    useSessionDrafts.setState({ drafts: {}, answers: {}, sent: {} });
    vi.mocked(api.sessionRefresh).mockResolvedValue(scan());
    vi.mocked(api.sessionProjects).mockResolvedValue(["/work/app"]);
    vi.mocked(api.sessionLevelerProbe).mockResolvedValue([]);
    vi.mocked(api.sessionRead).mockResolvedValue(
      read({ agent: "codeleveler", messages: [], older_cursor: null })
    );
    vi.mocked(api.sessionFind).mockResolvedValue(null);
    vi.mocked(api.sessionLevelerOperations).mockResolvedValue([]);
    vi.mocked(api.aggregateRequestLogsBySession).mockResolvedValue([]);
  });

  it("does not send when Enter only confirms the input method", async () => {
    await open(idle());
    const box = await composer();
    fireEvent.change(box, { target: { value: "你好" } });
    fireEvent.keyDown(box, { key: "Enter", isComposing: true });
    fireEvent.keyDown(box, { key: "Enter", keyCode: 229 });
    fireEvent.keyDown(box, { key: "Enter", shiftKey: true });
    expect(api.sessionLevelerSend).not.toHaveBeenCalled();

    vi.mocked(api.sessionLevelerSend).mockResolvedValue({
      view: idle(),
    } as never);
    fireEvent.keyDown(box, { key: "Enter" });
    await waitFor(() => expect(box).toHaveValue(""));
    expect(api.sessionLevelerSend).toHaveBeenCalledTimes(1);
    expect(vi.mocked(api.sessionLevelerSend).mock.calls[0][0].generation).toBe(
      1
    );
  });

  it("never resends a message with an unknown result on its own", async () => {
    await open(idle());
    vi.mocked(api.sessionLevelerSend).mockImplementation(async (_s, _c, id) => {
      const unresolved = [operation({ operation_id: id })];
      vi.mocked(api.sessionLevelerView).mockResolvedValue(
        idle({ unresolved_operations: unresolved })
      );
      throw error("LEVELER_OUTCOME_UNKNOWN");
    });
    const box = await composer();
    fireEvent.change(box, { target: { value: "ship it now" } });
    fireEvent.click(await button("Send"));

    expect(
      await screen.findByText(
        /Not sure this message was delivered/,
        undefined,
        {
          timeout: 2500,
        }
      )
    ).toBeInTheDocument();
    expect(screen.getByText("ship it now")).toBeInTheDocument();
    expect(box).toHaveValue("");
    expect(api.sessionLevelerSend).toHaveBeenCalledTimes(1);

    // 核对沿用原编号，后端只查不发。
    const firstId = vi.mocked(api.sessionLevelerSend).mock.calls[0][2];
    fireEvent.click(await button("Check"));
    expect(await screen.findByText(/still not sure/)).toBeInTheDocument();
    expect(vi.mocked(api.sessionLevelerSend).mock.calls[1][2]).toBe(firstId);

    // 用户判断没送到：先登记已知晓，再把原文放回输入框，由他自己发。
    vi.mocked(api.sessionLevelerView).mockResolvedValue(idle());
    fireEvent.click(await button(/Not delivered/));
    await waitFor(() => expect(box).toHaveValue("ship it now"));
    expect(api.sessionLevelerAcknowledgeOperation).toHaveBeenCalledWith(
      expect.anything(),
      firstId
    );
    expect(api.sessionLevelerSend).toHaveBeenCalledTimes(2);
  });

  it("shows unknown results left over from before a restart", async () => {
    vi.mocked(api.sessionLevelerAttach).mockRejectedValue(
      error("LEVELER_RUNTIME_OFFLINE")
    );
    vi.mocked(api.sessionLevelerOperations).mockResolvedValue([operation()]);
    await open(null);
    expect(
      await screen.findByText(/Not sure your last message was delivered/)
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Check" })).toBeNull();
    vi.mocked(api.sessionLevelerOperations).mockResolvedValue([
      operation({ acknowledged: true }),
    ]);
    fireEvent.click(await button("Got it"));
    await waitFor(() =>
      expect(screen.queryByText(/Not sure your last message/)).toBeNull()
    );
  });

  it("asks again before a lasting approval and says it was confirmed", async () => {
    vi.mocked(api.sessionLevelerApproval).mockResolvedValue({
      view: idle(),
    } as never);
    await open(
      liveView({
        capabilities: can("muxlayer_approval"),
        approval: {
          request_id: "ap-1",
          tool: "shell",
          summary: "Run a command",
          command: "rm -rf build",
          risks: [],
          options: [],
          choices: [
            {
              decision: "approve_once",
              scope: "single",
              requires_confirmation: false,
            },
            {
              decision: "approve_always",
              scope: "persistent",
              requires_confirmation: true,
            },
            { decision: "deny", scope: "single", requires_confirmation: false },
          ],
        },
      })
    );
    expect(await screen.findByText("rm -rf build")).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Allow for this session" })
    ).toBeNull();
    fireEvent.click(await button("Always allow"));
    fireEvent.click(
      await screen.findByRole("menuitem", { name: "Always allow…" })
    );
    expect(api.sessionLevelerApproval).not.toHaveBeenCalled();
    fireEvent.click(await button("Yes, always allow"));
    await waitFor(() =>
      expect(api.sessionLevelerApproval).toHaveBeenCalledWith(
        expect.anything(),
        "ap-1",
        "approve_always",
        true
      )
    );
  });

  it("answers each question on its own and points at the missing one", async () => {
    const question = {
      header: "",
      kind: "single",
      options: ["Yes", "No"],
      allow_other: false,
    };
    await open(
      liveView({
        capabilities: can("muxlayer_clarification"),
        clarification: {
          request_id: "cl-1",
          question: "",
          options: [],
          questions: [
            { ...question, question: "Keep the cache?" },
            { ...question, question: "Run the tests?" },
          ],
        },
      })
    );
    vi.mocked(api.sessionLevelerClarification).mockRejectedValue(
      error("LEVELER_ANSWER_MISSING", '{"questions":[1]}')
    );
    const [firstYes, secondYes] = await screen.findAllByRole("button", {
      name: "Yes",
    });
    fireEvent.click(firstYes);
    fireEvent.click(await button("Submit answers"));
    expect(
      await screen.findByText("This one is not answered yet")
    ).toBeInTheDocument();
    expect(secondYes).toHaveFocus();
    expect(firstYes).toHaveAttribute("aria-pressed", "true");

    vi.mocked(api.sessionLevelerClarification).mockResolvedValue({
      view: idle(),
    } as never);
    fireEvent.click(secondYes);
    expect(screen.queryByText("This one is not answered yet")).toBeNull();
    fireEvent.click(await button("Submit answers"));
    await waitFor(() =>
      expect(api.sessionLevelerClarification).toHaveBeenLastCalledWith(
        expect.anything(),
        "cl-1",
        ["Yes", "Yes"]
      )
    );
  });

  it("shows which reconnect attempt it is and can stop it", async () => {
    await open(
      liveView({
        connection: "reconnecting",
        runtime_online: false,
        reconnect_attempt: 3,
        capabilities: can("muxlayer_reconnect"),
      })
    );
    expect(await screen.findByText(/attempt 3 of 8/)).toBeInTheDocument();
    const stopped = liveView({
      connection: "offline",
      connection_error: "reconnect_cancelled",
      runtime_online: false,
      capabilities: can("muxlayer_reconnect", "muxlayer_open"),
    });
    vi.mocked(api.sessionLevelerCancelReconnect).mockResolvedValue(stopped);
    vi.mocked(api.sessionLevelerView).mockResolvedValue(stopped);
    fireEvent.click(await button("Stop trying"));
    expect(
      await screen.findByText(/Automatic reconnecting stopped/)
    ).toBeInTheDocument();

    vi.mocked(api.sessionLevelerReconnect).mockResolvedValue(idle());
    vi.mocked(api.sessionLevelerView).mockResolvedValue(idle());
    fireEvent.click(await button("Reconnect"));
    await waitFor(() =>
      expect(screen.queryByText(/reconnecting stopped/i)).toBeNull()
    );
    // 重连只恢复连接，不启动程序，也不接着做任务。
    expect(api.sessionLevelerOpen).not.toHaveBeenCalled();
    expect(api.sessionLevelerResume).not.toHaveBeenCalled();
  });

  it("offers to continue the last task only when there is one", async () => {
    await open(
      idle({
        resumable_task: true,
        capabilities: can("muxlayer_submit", "muxlayer_resume"),
      })
    );
    vi.mocked(api.sessionLevelerResume).mockResolvedValue({
      view: idle(),
    } as never);
    fireEvent.click(await button("Continue the last task"));
    await waitFor(() =>
      expect(screen.queryByText("Continue the last task")).toBeNull()
    );
    expect(api.sessionLevelerResume).toHaveBeenCalledTimes(1);
  });

  it("hides continuing while an earlier attempt is still undecided", async () => {
    await open(
      idle({
        resumable_task: true,
        capabilities: can("muxlayer_submit", "muxlayer_resume"),
        unresolved_operations: [operation({ kind: "resume_task" })],
      })
    );
    expect(
      await screen.findByText(/Not sure the task was continued/)
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Continue the last task" })
    ).toBeNull();
  });

  it("shows the resume command given by the backend for read-only tools", async () => {
    vi.mocked(api.sessionList).mockResolvedValue(
      page([
        levelerItem({
          agent: "codex",
          native_session_id: "cx",
          resume_command: "codex resume cx",
        }),
      ])
    );
    renderWithProviders(<Sessions />, {
      route: "/sessions?agent=codex&id=cx&ns=a",
    });
    expect(await screen.findByText("codex resume cx")).toBeInTheDocument();
    expect(api.sessionLevelerView).not.toHaveBeenCalled();
  });

  it("clears an undecided creation once the user has noted it", async () => {
    const waiting = {
      agent: "codeleveler",
      native_session_id: "",
      namespace: "a",
      reasons: ["outcome_unknown" as const],
    };
    vi.mocked(api.sessionList).mockResolvedValue(
      page([], { attention: [waiting], attention_total: 1 })
    );
    vi.mocked(api.sessionLevelerOperations).mockResolvedValue([
      operation({ kind: "create_session" }),
    ]);
    renderWithProviders(<Sessions />);
    fireEvent.click(await button(/not sure it was created/));
    expect(await screen.findByText(/Check the list first/)).toBeInTheDocument();
    expect(api.sessionLevelerAttach).not.toHaveBeenCalled();
    vi.mocked(api.sessionList).mockResolvedValue(page([]));
    fireEvent.click(await button("Got it"));
    await waitFor(() =>
      expect(screen.queryByText(/Check the list first/)).toBeNull()
    );
    expect(await screen.findByText("No sessions yet")).toBeInTheDocument();
  });

  it("checks an undecided creation with the same request", async () => {
    vi.mocked(api.sessionList).mockResolvedValue(page([]));
    renderWithProviders(<Sessions />);
    fireEvent.click((await screen.findAllByText("New CodeLeveler session"))[0]);
    fireEvent.change(await screen.findByLabelText("Project folder"), {
      target: { value: "/work/app" },
    });
    vi.mocked(api.sessionLevelerCreate).mockRejectedValue(
      error("LEVELER_OUTCOME_UNKNOWN")
    );
    fireEvent.click(await button("Create"));
    expect(
      await screen.findByText(/Checking never creates a second one/)
    ).toBeInTheDocument();
    vi.mocked(api.sessionLevelerCreate).mockResolvedValue(idle());
    vi.mocked(api.sessionLevelerView).mockResolvedValue(idle());
    await act(async () => {
      fireEvent.click(await button("Check"));
    });
    const ids = vi
      .mocked(api.sessionLevelerCreate)
      .mock.calls.map((call) => call[3]);
    expect(ids).toHaveLength(2);
    expect(ids[0]).toBe(ids[1]);
    // 还没进索引，也能直接进到新会话里。
    expect(await composer()).toBeInTheDocument();
  });
});
