import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { I18nProvider } from "@/lib/i18n";

vi.mock("@/lib/api");

import * as api from "@/lib/api";
import { renderWithProviders } from "@/components/test-utils";
import { Sessions } from "./Sessions";
import { useSessionDrafts } from "@/store/sessionDrafts";
import {
  capabilities,
  item,
  liveView,
  message,
  page,
  read,
  scan,
} from "./sessions/fixtures";

describe("Sessions", () => {
  beforeEach(() => {
    localStorage.setItem("agentgate_locale", "en");
    localStorage.setItem("muxlayer_session_panel", "1");
    useSessionDrafts.setState({ drafts: {}, answers: {}, sent: {} });
    vi.mocked(api.sessionFind).mockResolvedValue(null);
    vi.mocked(api.sessionLevelerOperations).mockResolvedValue([]);
    vi.mocked(api.aggregateRequestLogsBySession).mockResolvedValue([]);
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
    fireEvent.change(screen.getByLabelText("Tool"), {
      target: { value: "codeleveler" },
    });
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
    fireEvent.click(screen.getByRole("button", { name: "Earlier messages" }));
    expect(await screen.findByText("earlier question")).toBeInTheDocument();
    expect(screen.getByText("please fix")).toBeInTheDocument();
  });

  it("folds long system instructions so the conversation stays readable", async () => {
    vi.mocked(api.sessionList).mockResolvedValue(page([item()]));
    vi.mocked(api.sessionRead).mockResolvedValue(
      read({
        messages: [
          message({
            id: "sys",
            role: "system",
            text: "You are Codex\nlong rules",
            auxiliary: true,
          }),
          message({ id: "u", text: "reply OK" }),
        ],
      })
    );
    renderWithProviders(<Sessions />);
    fireEvent.click(
      await screen.findByRole("button", { name: /Fix the parser/ })
    );
    const body = await screen.findByText(/long rules/);
    const fold = body.closest("details");
    expect(fold).not.toBeNull();
    expect(fold).not.toHaveAttribute("open");
    expect(screen.getByText("reply OK").closest("details")).toBeNull();
  });

  it("says the cost is unknown instead of $0 and links to this session only", async () => {
    vi.mocked(api.sessionList).mockResolvedValue(page([item()]));
    vi.mocked(api.aggregateRequestLogsBySession).mockResolvedValue([
      {
        session_id: "native-1",
        source: "gateway",
        provider: "P",
        providers: ["P"],
        model: "m",
        first_seen: "2026-04-01T00:00:00Z",
        last_seen: "2026-04-01T00:00:00Z",
        request_count: 2,
        input_tokens: 10,
        output_tokens: 5,
        cache_read_tokens: 0,
        cache_write_tokens: 0,
        cost: 0,
        unpriced_count: 2,
      },
    ]);
    const router = createMemoryRouter(
      [
        { path: "/sessions", element: <Sessions /> },
        { path: "/requests", element: null },
      ],
      { initialEntries: ["/sessions"] }
    );
    render(
      <I18nProvider>
        <RouterProvider router={router} />
      </I18nProvider>
    );
    fireEvent.click(
      await screen.findByRole("button", { name: /Fix the parser/ })
    );
    const usage = await screen.findByText(/2 requests, 15 tokens/);
    expect(usage).toHaveTextContent("No price");
    expect(usage).not.toHaveTextContent("$0");
    fireEvent.click(screen.getByRole("button", { name: /requests/i }));
    await waitFor(() =>
      expect(router.state.location.search).toBe("?session=native-1")
    );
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
    fireEvent.click(
      await screen.findByRole("button", { name: /Fix the parser/ })
    );
    expect(await screen.findByText("Running (recorded)")).toBeInTheDocument();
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
      await screen.findByText("Session history could not be read")
    ).toBeInTheDocument();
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
      screen.getByText("Claude Code history folder was not found")
    ).toBeInTheDocument();
    expect(screen.queryByText(/could not be read/)).toBeNull();
  });

  it("attaches a codeleveler session and does not attach codex", async () => {
    vi.mocked(api.sessionLevelerAttach).mockResolvedValue(
      liveView({
        capabilities: {
          ...capabilities,
          muxlayer_steer: true,
          muxlayer_interrupt: true,
        },
      })
    );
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
    expect(screen.getByRole("button", { name: "Add" })).toBeInTheDocument();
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

  it("keeps each draft with its own session and drops the previous live view", async () => {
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

    fireEvent.click(screen.getByRole("button", { name: /Goal A/ }));
    expect(await screen.findByText("answer A")).toBeInTheDocument();
    expect(document.querySelector("textarea")).toHaveValue("draft for A");
  });

  it("keeps the draft when a send is rejected", async () => {
    vi.mocked(api.sessionLevelerAttach).mockResolvedValue(
      liveView({
        turn_running: false,
        capabilities: { ...capabilities, muxlayer_submit: true },
      })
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
    expect(await screen.findByText(/version conflict/)).toBeInTheDocument();
    expect(composer).toHaveValue("keep me");
  });

  it("refreshes from the button without adding a second session list", async () => {
    renderWithProviders(<Sessions />);
    await screen.findByText("No sessions yet");
    const calls = vi.mocked(api.sessionRefresh).mock.calls.length;
    fireEvent.click(screen.getByRole("button", { name: "Rescan history" }));
    await waitFor(() =>
      expect(vi.mocked(api.sessionRefresh).mock.calls.length).toBeGreaterThan(
        calls
      )
    );
  });
});
