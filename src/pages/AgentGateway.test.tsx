import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, screen, waitFor, within } from "@testing-library/react";

vi.mock("@/lib/api");

import * as api from "@/lib/api";
import { renderWithProviders } from "@/components/test-utils";
import { ToastContainer } from "@/components/common/Toast";
import { useAgentGateway } from "@/store/agentGateway";
import type { AgentGatewayTaskDetail, TaskSummary } from "@/lib/bindings";
import { AgentGateway } from "./AgentGateway";
import { ServicePage } from "./agents/ServicePage";

function agent(
  id: "codex-native" | "claude-code",
  overrides: Partial<api.AgentGatewayAgentStatus> = {}
): api.AgentGatewayAgentStatus {
  return {
    id,
    name: id === "codex-native" ? "Codex" : "Claude Code",
    installed: true,
    executable:
      id === "codex-native"
        ? "/opt/homebrew/bin/codex"
        : "/Users/me/.local/bin/claude",
    version:
      id === "codex-native" ? "codex-cli 0.162.1" : "2.1.302 (Claude Code)",
    state: "available",
    available: true,
    auth_state: "authenticated",
    auth_detail: "Logged in",
    source: id === "codex-native" ? "OpenAI Native" : "DeepSeek",
    model: id === "codex-native" ? "gpt-6.1-sol" : "deepseek-flash[1m]",
    config_path:
      id === "codex-native"
        ? "/Users/me/.codex/config.toml"
        : "/Users/me/.claude/settings.json",
    configured_path: null,
    detection: "common",
    warnings: [],
    error: null,
    aliases: id === "codex-native" ? ["codex"] : ["claude"],
    description: "",
    protocol: "native",
    adapter: id === "codex-native" ? "native-codex" : "native-claude",
    discovery_status: "available",
    enabled: true,
    trusted: true,
    capabilities: ["run", "read_only"],
    registry_source: "bundled",
    profiles: [],
    website: null,
    install_hint: null,
    icon: null,
    ...overrides,
  };
}

function client(
  id: "codeleveler" | "pi",
  overrides: Partial<api.AgentGatewayClientStatus> = {}
): api.AgentGatewayClientStatus {
  return {
    id,
    name: id === "pi" ? "Pi Agent" : "CodeLeveler",
    installed: true,
    version: id === "pi" ? "1.3.0" : "1.0.16",
    executable: id === "pi" ? "/usr/local/bin/pi" : "/opt/homebrew/bin/leveler",
    config_path:
      id === "pi"
        ? "/Users/me/.pi/agent/mcp.json"
        : "/Users/me/.leveler/config.toml",
    config_exists: true,
    mcp_name: "muxlayer",
    config_status: "not_configured",
    configured: false,
    managed: false,
    matching: false,
    command: null,
    args: [],
    copy_command: "/opt/homebrew/bin/agentgate-serve",
    copy_args: ["mcp-agent"],
    copy_json:
      '{"mcpServers":{"muxlayer":{"command":"/opt/homebrew/bin/agentgate-serve","args":["mcp-agent"]}}}',
    copy_toml: '[[mcp_servers]]\nname = "muxlayer"',
    compatibility: "Compatibility details",
    requires_upgrade: id === "codeleveler",
    warning:
      id === "codeleveler"
        ? "This version predates the MCP isError fix."
        : null,
    error: null,
    live_status_available: false,
    live_status_note: "Configuration presence is not an online status.",
    ...overrides,
  };
}

function overview(
  overrides: Partial<api.AgentGatewayOverview> = {}
): api.AgentGatewayOverview {
  return {
    cli: {
      installed: true,
      path: "/opt/homebrew/bin/agentgate-serve",
      version: "agentgate 2.0.8",
      detection: "common",
      error: null,
      install_hint: "install",
      download_url: "https://example.test",
    },
    data_dir: "/Users/me/.muxlayer",
    agents: [agent("codex-native"), agent("claude-code")],
    service: {
      installed: true,
      cli_path: "/opt/homebrew/bin/agentgate-serve",
      cli_version: "agentgate 2.0.8",
      data_dir: "/Users/me/.muxlayer",
      running: true,
      service_version: "2.0.8",
      running_tasks: [],
      agents: [],
      last_error: null,
      error: null,
      install_hint: "install",
      download_url: "https://example.test",
    },
    hosts: [],
    registry_errors: [],
    registry_revision: 1,
    clients: [
      client("codeleveler", {
        config_status: "configured",
        configured: true,
        managed: true,
        matching: true,
      }),
      client("pi"),
    ],
    ...overrides,
  };
}

function manager(
  overrides: Partial<api.GatewayManagerStatus> = {}
): api.GatewayManagerStatus {
  return {
    model: null,
    model_error: null,
    model_start_error: null,
    model_starting: false,
    model_auto_start: true,
    agent: overview().service,
    agent_start_error: null,
    agent_starting: false,
    agent_auto_start: true,
    bundled_cli: "/Users/me/.muxlayer/bin/agentgate-serve",
    ...overrides,
  };
}

function task(overrides: Partial<TaskSummary> = {}): TaskSummary {
  return {
    task_id: "task-9",
    session_id: "session-9",
    agent: "codex-native",
    state: "running",
    prompt_preview: "Review the parser",
    cancel_requested: false,
    created_at: "2026-04-01T00:00:00Z",
    started_at: "2026-04-01T00:00:00Z",
    finished_at: null,
    timeout_secs: 600,
    has_final_answer: false,
    error: null,
    ...overrides,
  };
}

function taskDetail(
  overrides: Partial<AgentGatewayTaskDetail> = {}
): AgentGatewayTaskDetail {
  return {
    task_id: "task-9",
    session_id: "session-9",
    state: "running",
    prompt: "Review the parser and list problems",
    final_answer: null,
    error: null,
    cancel_requested: false,
    created_at: "2026-04-01T00:00:00Z",
    started_at: "2026-04-01T00:00:00Z",
    finished_at: null,
    timeout_secs: 600,
    ...overrides,
  };
}

function taskList(tasks: TaskSummary[], total = tasks.length) {
  return {
    page: {
      tasks,
      total,
      next_offset: total > tasks.length ? tasks.length : null,
      running: 0,
    },
    service_running: true,
  };
}

const renderPage = (route = "/agents") =>
  renderWithProviders(
    <>
      <AgentGateway />
      <ToastContainer />
    </>,
    { route }
  );

const renderService = () =>
  renderWithProviders(
    <>
      <ServicePage />
      <ToastContainer />
    </>,
    { route: "/service" }
  );

const tool = (name: string) => screen.findByRole("group", { name });
const click = async (within_: HTMLElement, name: string | RegExp) =>
  fireEvent.click(within(within_).getByRole("button", { name }));
const dialog = () => screen.findByRole("dialog");
const details = (name: string) =>
  screen.findByRole("button", { name: `${name} Details` });

async function testCodex() {
  await click(await tool("Codex"), "Test call…");
  await click(await dialog(), "Start test");
}

describe("AgentGateway", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    localStorage.clear();
    useAgentGateway.setState({
      overview: null,
      overviewError: null,
      isDetecting: false,
      manager: null,
      managerError: null,
      tests: {},
    });
    vi.mocked(api.listAgentGatewayTasks).mockResolvedValue(taskList([]));
    localStorage.setItem("agentgate_locale", "en");
    vi.mocked(api.getAgentGatewayOverview).mockResolvedValue(overview());
    vi.mocked(api.getGatewayManagerStatus).mockResolvedValue(manager());
    vi.mocked(api.setAgentGatewayAgentPath).mockResolvedValue({
      status: agent("codex-native", { configured_path: "/new/codex" }),
      requires_service_restart: false,
    });
    vi.mocked(api.setAgentGatewayServePath).mockResolvedValue(overview().cli);
    vi.mocked(api.setAgentGatewayAutoStart).mockResolvedValue(true);
    vi.mocked(api.testAgentGatewayAgent).mockResolvedValue({
      success: true,
      agent: "codex-native",
      state: "completed",
      task_id: "task-1",
      session_id: "session-1",
      final_answer: "AGENTGATE_OK",
      error: null,
      failure: null,
      duration_ms: 42,
      started_service: false,
    });
    vi.mocked(api.getAgentGatewayServiceStatus).mockResolvedValue(
      overview().service
    );
    vi.mocked(api.startAgentGatewayService).mockResolvedValue(
      overview().service
    );
    vi.mocked(api.stopAgentGatewayService).mockResolvedValue({
      stopped: true,
      running_task_count: 0,
      running_task_ids: [],
      status: overview().service,
    });
    vi.mocked(api.restartAgentGatewayService).mockResolvedValue({
      stopped: true,
      running_task_count: 0,
      running_task_ids: [],
      status: overview().service,
    });
    vi.mocked(api.configureAgentGatewayMcp).mockResolvedValue({
      status: client("codeleveler", {
        config_status: "configured",
        configured: true,
        managed: true,
        matching: true,
      }),
      message: "saved",
    });
    vi.mocked(api.removeAgentGatewayMcp).mockResolvedValue({
      status: client("codeleveler"),
      message: "removed",
    });
    vi.mocked(api.getAgentGatewayDiagnostics).mockResolvedValue("diag text");
    vi.mocked(api.openAgentGatewayDataDir).mockResolvedValue(true);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: vi.fn().mockResolvedValue(undefined) },
    });
  });

  it("uses the approved structure: title, runtime strip, agents, hosts and example", async () => {
    renderPage();
    expect(await screen.findByText("Agent service running")).toBeVisible();
    expect(
      screen.getByRole("heading", { name: "External agents" })
    ).toBeInTheDocument();
    expect(screen.getByText("agentgate-serve · MCP stdio")).toBeInTheDocument();
    expect(
      screen.getByRole("link", { name: "Manage service" })
    ).toHaveAttribute("href", "/service");

    const codex = await tool("Codex");
    expect(within(codex).getByText("/opt/homebrew/bin/codex")).toBeVisible();
    expect(codex).toHaveTextContent("Not tested");
    expect(
      within(codex).getByRole("button", { name: "Edit path…" })
    ).toBeInTheDocument();
    expect(
      within(codex).getByRole("button", { name: "Test call…" })
    ).toBeEnabled();

    expect(
      screen.getByRole("heading", { name: "Read-only call example" })
    ).toBeInTheDocument();
    const sample = screen.getByText(/agent_list/);
    expect(sample).toHaveTextContent(
      /agent_list\s+→\s+agent_run\s+→\s+agent_status/
    );
    expect(sample).toHaveTextContent(/"agent": "codex-native"/);
    expect(sample).toHaveTextContent(/"permission": "read_only"/);
    expect(screen.getByRole("region", { name: "Tasks" })).toBeInTheDocument();
  });

  it("shows host integrations and runs one-click setup, verify and disconnect", async () => {
    vi.mocked(api.getAgentGatewayOverview).mockResolvedValue(
      overview({
        hosts: [
          {
            host_id: "claude-code",
            name: "Claude Code",
            installed: true,
            version: "2.1.358",
            executable: "/opt/homebrew/bin/claude",
            integration_mode: "mcp+skill",
            mcp_state: "not_configured",
            skill_state: "not_installed",
            skill_version: null,
            ready: false,
            verification_state: "not_configured",
            verification_detail: null,
            mcp_tools_verified: false,
            skill_loadable: null,
            config_path: "/Users/me/.claude.json",
            skill_path: "/Users/me/.claude/skills/agent-delegate",
            requires_reload: true,
            can_setup: true,
            can_remove: false,
            warnings: [],
            error: null,
          },
        ],
      })
    );
    vi.mocked(api.setupAgentGatewayHost).mockResolvedValue({
      host_id: "claude-code",
      action: "configured",
      mcp_state: "configured",
      skill_state: "installed",
      mcp_changed: true,
      skill_changed: true,
      skill_version: "1.0.0",
      skill_trusted: false,
      verification_state: "verified",
      verification_detail: null,
      mcp_tools_verified: true,
      skill_loadable: null,
      backup_paths: [],
      warnings: [],
      message: "saved",
    });
    vi.mocked(api.verifyAgentGatewayHost).mockResolvedValue({
      host_id: "claude-code",
      config_valid: true,
      mcp_configured: true,
      gateway_entry_matches: true,
      skill_installed: true,
      skill_matches_release: true,
      mcp_tools_verified: true,
      skill_loadable: null,
      verification_state: "verified",
      ok: true,
      details: [],
    });
    renderPage();
    expect(
      await screen.findByRole("heading", { name: /Host integrations/ })
    ).toBeInTheDocument();
    const region = await screen.findByRole("region", {
      name: /Host integrations/,
    });
    const host = within(region).getByRole("group", { name: "Claude Code" });
    await click(host, "Connect");
    await click(await dialog(), "Connect");
    await waitFor(() =>
      expect(api.setupAgentGatewayHost).toHaveBeenCalledWith(
        "claude-code",
        false
      )
    );
    await waitFor(() => expect(api.getAgentGatewayOverview).toHaveBeenCalled());
    await waitFor(() =>
      expect(
        within(region).getByRole("group", { name: "Claude Code" })
      ).toBeInTheDocument()
    );
    await waitFor(() =>
      expect(api.verifyAgentGatewayHost).toHaveBeenCalledTimes(0)
    );
    const overviewCallsBeforeCheck = vi.mocked(api.getAgentGatewayOverview).mock
      .calls.length;
    await click(
      within(region).getByRole("group", { name: "Claude Code" }),
      "Check"
    );
    await waitFor(() =>
      expect(api.verifyAgentGatewayHost).toHaveBeenCalledWith("claude-code")
    );
    await waitFor(() =>
      expect(
        vi.mocked(api.getAgentGatewayOverview).mock.calls.length
      ).toBeGreaterThan(overviewCallsBeforeCheck)
    );
  });

  it("says the service is stopped when the manager says so", async () => {
    vi.mocked(api.getGatewayManagerStatus).mockResolvedValue(
      manager({
        agent: { ...overview().service, running: false },
      })
    );
    renderPage();
    expect(await screen.findByText("Agent service stopped")).toBeVisible();
  });

  it("shows an install entry and hides the test call when an Agent is missing", async () => {
    const missing = {
      installed: false,
      state: "not_installed",
      available: false,
      version: null,
      executable: null,
      source: "Unknown",
      model: null,
    };
    vi.mocked(api.getAgentGatewayOverview).mockResolvedValue(
      overview({
        agents: [agent("codex-native", missing), agent("claude-code", missing)],
      })
    );
    renderPage();
    for (const name of ["Codex", "Claude Code"]) {
      const row = await tool(name);
      expect(row).toHaveTextContent("Not installed");
      expect(
        within(row).getByRole("button", { name: "How to install" })
      ).toBeInTheDocument();
      expect(
        within(row).queryByRole("button", { name: "Test call…" })
      ).toBeNull();
    }
  });

  it("shows executable paths in the list and versions only in details", async () => {
    renderPage();
    const codex = await tool("Codex");
    expect(within(codex).getByText("/opt/homebrew/bin/codex")).toBeVisible();
    expect(screen.queryByText("codex-cli 0.162.1")).not.toBeInTheDocument();
    fireEvent.click(
      within(codex).getByRole("button", { name: "Codex Details" })
    );
    expect(await screen.findByText("codex-cli 0.162.1")).toBeInTheDocument();
  });

  it("says Codex uses its own default model, not the one in its config", async () => {
    renderPage("/agents?agent=codex-native");
    expect(
      await screen.findByText(/Your Codex config is not used/)
    ).toBeInTheDocument();
    expect(screen.queryByText("gpt-6.1-sol")).toBeNull();
  });

  it("saves a manual agent path and says when a restart is needed", async () => {
    vi.mocked(api.setAgentGatewayAgentPath).mockResolvedValue({
      status: agent("codex-native", { configured_path: "/new/codex" }),
      requires_service_restart: true,
    });
    renderPage();
    await click(await tool("Codex"), "Edit path…");
    fireEvent.change(screen.getByLabelText("Full path"), {
      target: { value: "/new/codex" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(api.setAgentGatewayAgentPath).toHaveBeenCalledWith(
        "codex-native",
        "/new/codex"
      )
    );
    expect(
      await screen.findByText(/Restart the service to use it/)
    ).toBeVisible();
  });

  it("returns a manual path to automatic detection", async () => {
    vi.mocked(api.getAgentGatewayOverview).mockResolvedValue(
      overview({
        agents: [agent("codex-native", { configured_path: "/new/codex" })],
      })
    );
    renderPage();
    await click(await tool("Codex"), "Edit path…");
    fireEvent.click(screen.getByRole("button", { name: "Find automatically" }));
    await waitFor(() =>
      expect(api.setAgentGatewayAgentPath).toHaveBeenCalledWith(
        "codex-native",
        null
      )
    );
  });

  it("shows unverified Codex auth without claiming it is available", async () => {
    vi.mocked(api.getAgentGatewayOverview).mockResolvedValue(
      overview({
        agents: [
          agent("codex-native", {
            state: "unverified",
            available: true,
            auth_state: "unknown",
            auth_detail: "",
          }),
          agent("claude-code"),
        ],
      })
    );
    renderPage();
    const codex = await tool("Codex");
    expect(codex).toHaveTextContent("Sign-in not verified");
    expect(codex).not.toHaveTextContent("Verified");
    expect(
      within(codex).getByRole("button", { name: "Test call…" })
    ).toBeEnabled();
  });

  it("promotes an Agent to verified after a real successful test", async () => {
    vi.mocked(api.getAgentGatewayOverview).mockResolvedValue(
      overview({
        agents: [
          agent("codex-native", {
            state: "unverified",
            available: true,
            auth_state: "unknown",
            auth_detail: "",
          }),
        ],
      })
    );
    renderPage();
    const row = await tool("Codex");
    await click(row, "Test call…");
    const cost = await dialog();
    expect(cost).toHaveTextContent(/a little of your quota/);
    expect(api.testAgentGatewayAgent).not.toHaveBeenCalled();
    await click(cost, "Start test");
    expect(
      await screen.findByText(/You can hand it tasks now/)
    ).toBeInTheDocument();
    await waitFor(() => expect(row).toHaveTextContent("Verified"));
  });

  it("explains a failed test from its reason and keeps the raw text in details", async () => {
    vi.mocked(api.testAgentGatewayAgent).mockResolvedValue({
      success: false,
      agent: "codex-native",
      state: "failed",
      task_id: "task-401",
      session_id: "session-401",
      final_answer: null,
      error: "unexpected status 401 Unauthorized",
      failure: "agent_failed",
      duration_ms: 100,
      started_service: false,
    });
    renderPage();
    await testCodex();
    expect(
      await screen.findByText(/most likely because of sign-in, quota or model/)
    ).toBeInTheDocument();
    expect(screen.queryByText(/unexpected status 401/)).toBeNull();
    fireEvent.click(await details("Codex"));
    expect(await screen.findByText("Technical details")).toBeInTheDocument();
    expect(screen.getByText(/unexpected status 401/)).toBeInTheDocument();
  });

  it("tells a timeout apart from a failure", async () => {
    vi.mocked(api.testAgentGatewayAgent).mockResolvedValue({
      success: false,
      agent: "codex-native",
      state: "running",
      task_id: "t",
      session_id: "s",
      final_answer: null,
      error: "x",
      failure: "timed_out",
      duration_ms: 120_000,
      started_service: false,
    });
    renderPage();
    await testCodex();
    expect(
      await screen.findByText(/No answer after three minutes/)
    ).toBeInTheDocument();
  });

  it("keeps historical service errors out of the healthy runtime summary", async () => {
    const service = {
      ...overview().service,
      running: true,
      last_error: "ERROR: database is locked",
    };
    vi.mocked(api.getAgentGatewayOverview).mockResolvedValue(
      overview({ service })
    );
    vi.mocked(api.getGatewayManagerStatus).mockResolvedValue(
      manager({ agent: service })
    );
    renderPage();
    expect(await screen.findByText("Agent service running")).toBeVisible();
    expect(
      screen.queryByText("ERROR: database is locked")
    ).not.toBeInTheDocument();
  });

  it("shows the service as running when the manager says so despite a stale overview", async () => {
    vi.mocked(api.getAgentGatewayOverview).mockResolvedValue(
      overview({
        service: {
          ...overview().service,
          running: false,
          error: "stale overview error",
        },
      })
    );
    renderPage();
    expect(await screen.findByText("Agent service running")).toBeVisible();
    expect(screen.queryByText("stale overview error")).toBeNull();
  });

  it("guides to the download when the command-line tool is missing", async () => {
    vi.mocked(api.getAgentGatewayOverview).mockResolvedValue(
      overview({
        cli: { ...overview().cli, installed: false, path: null, version: null },
      })
    );
    renderPage();
    expect(
      await screen.findByText(/agentgate-serve command-line tool is missing/)
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "Open download page" })
    ).toBeInTheDocument();
    expect(
      within(await tool("Codex")).getByRole("button", { name: "Test call…" })
    ).toBeDisabled();
  });

  describe("tasks", () => {
    it("lists tasks, opens one and asks before cancelling", async () => {
      vi.mocked(api.listAgentGatewayTasks).mockResolvedValue(
        taskList([task()])
      );
      vi.mocked(api.getAgentGatewayTask).mockResolvedValue(taskDetail());
      vi.mocked(api.cancelAgentGatewayTask).mockResolvedValue(
        taskDetail({ cancel_requested: true })
      );
      renderPage();
      fireEvent.click(
        await screen.findByRole("button", { name: /Review the parser/ })
      );
      expect(
        await screen.findByText("Review the parser and list problems")
      ).toBeInTheDocument();
      expect(screen.getByText("10 min")).toBeInTheDocument();
      fireEvent.click(screen.getByRole("button", { name: "Cancel task…" }));
      expect(api.cancelAgentGatewayTask).not.toHaveBeenCalled();
      await click(await dialog(), "Cancel task");
      // 取消只是提出请求，没停下来之前不能说已经取消。
      expect(await screen.findByText("Cancelling…")).toBeInTheDocument();
      expect(screen.queryByText("Cancelled")).toBeNull();
      expect(screen.queryByRole("button", { name: "Cancel task…" })).toBeNull();
    });

    it("says a task ran into its time limit", async () => {
      const error = {
        code: "adapter" as const,
        message: "raw timeout",
        timed_out: true,
      };
      vi.mocked(api.listAgentGatewayTasks).mockResolvedValue(
        taskList([task({ state: "failed", error })])
      );
      vi.mocked(api.getAgentGatewayTask).mockResolvedValue(
        taskDetail({ state: "failed", error })
      );
      renderPage("/agents?task=task-9");
      expect(await screen.findByText(/hit its time limit/)).toBeInTheDocument();
      expect(
        await screen.findByRole("button", { name: /Timed out/ })
      ).toBeInTheDocument();
    });

    it("does not show a failed read as an empty list", async () => {
      vi.mocked(api.listAgentGatewayTasks).mockRejectedValue({
        code: "INTERNAL",
        message: "database is locked",
      });
      renderPage();
      expect(
        await screen.findByText("Could not read tasks")
      ).toBeInTheDocument();
      expect(screen.queryByText("No tasks yet")).toBeNull();
    });

    it("filters and pages on the backend", async () => {
      vi.mocked(api.listAgentGatewayTasks).mockResolvedValue(
        taskList([task()], 45)
      );
      renderPage();
      fireEvent.click(await screen.findByRole("button", { name: "Next" }));
      await waitFor(() =>
        expect(api.listAgentGatewayTasks).toHaveBeenLastCalledWith(
          expect.objectContaining({ offset: 1, states: [] })
        )
      );
      fireEvent.click(screen.getByRole("button", { name: "Not finished" }));
      await waitFor(() =>
        expect(api.listAgentGatewayTasks).toHaveBeenLastCalledWith(
          expect.objectContaining({
            offset: 0,
            states: ["failed", "cancelled", "interrupted"],
          })
        )
      );
    });
  });
});

describe("ServicePage", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    localStorage.clear();
    useAgentGateway.setState({
      overview: null,
      overviewError: null,
      isDetecting: false,
      manager: null,
      managerError: null,
      tests: {},
    });
    localStorage.setItem("agentgate_locale", "en");
    vi.mocked(api.getAgentGatewayOverview).mockResolvedValue(overview());
    vi.mocked(api.getGatewayManagerStatus).mockResolvedValue(manager());
    vi.mocked(api.getAgentGatewayServiceStatus).mockResolvedValue(
      overview().service
    );
    vi.mocked(api.startAgentGatewayService).mockResolvedValue(
      overview().service
    );
    vi.mocked(api.stopAgentGatewayService).mockResolvedValue({
      stopped: true,
      running_task_count: 0,
      running_task_ids: [],
      status: overview().service,
    });
    vi.mocked(api.restartAgentGatewayService).mockResolvedValue({
      stopped: true,
      running_task_count: 0,
      running_task_ids: [],
      status: overview().service,
    });
    vi.mocked(api.setAgentGatewayAutoStart).mockResolvedValue(true);
    vi.mocked(api.setAgentGatewayServePath).mockResolvedValue(overview().cli);
    vi.mocked(api.getAgentGatewayDiagnostics).mockResolvedValue("diag text");
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText: vi.fn().mockResolvedValue(undefined) },
    });
  });

  it("shows service controls, path, running tasks and diagnostics", async () => {
    renderService();
    expect(await screen.findByText("agentgate-serve")).toBeVisible();
    expect(
      screen.getByRole("heading", { name: "Agent Gateway" })
    ).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "View callers" })).toHaveAttribute(
      "href",
      "/agents"
    );
    const autoStart = screen.getByRole("switch", { name: "Start with app" });
    expect(autoStart).toBeChecked();
    expect(screen.getByText("/opt/homebrew/bin/agentgate-serve")).toBeVisible();
    expect(screen.getByText("Running tasks")).toBeVisible();
    expect(screen.getByText("None")).toBeVisible();
    const diagnostics = screen.getByText(/transport\s+stdio \/ local IPC/);
    expect(diagnostics).toHaveTextContent(/service\s+Running/);
    expect(diagnostics).toHaveTextContent(/permissions\s+read_only/);
    expect(diagnostics).toHaveTextContent(
      /adapters\s+codex-native, claude-code/
    );
    expect(
      screen.getByRole("button", { name: "Copy diagnostics" })
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Restart" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Stop" })).toBeInTheDocument();
  });

  it("stops gently first and only forces after showing which tasks would break", async () => {
    const runningService = {
      ...overview().service,
      running_tasks: ["task-9"],
    };
    vi.mocked(api.getAgentGatewayOverview).mockResolvedValue(
      overview({ service: runningService })
    );
    vi.mocked(api.getGatewayManagerStatus).mockResolvedValue(
      manager({ agent: runningService })
    );
    vi.mocked(api.stopAgentGatewayService).mockResolvedValueOnce({
      stopped: false,
      running_task_count: 1,
      running_task_ids: ["task-9"],
      status: runningService,
    });
    renderService();
    const stop = await screen.findByRole("button", { name: "Stop" });
    await waitFor(() => expect(stop).toBeEnabled());
    // 服务状态刷新完成前，确认框已经出现，但仍然禁止强制停止。
    let finishRefresh!: (status: api.GatewayManagerStatus) => void;
    vi.mocked(api.getGatewayManagerStatus).mockReturnValueOnce(
      new Promise((resolve) => {
        finishRefresh = resolve;
      })
    );
    fireEvent.click(stop);
    const warning = await dialog();
    expect(api.stopAgentGatewayService).toHaveBeenLastCalledWith(false);
    expect(warning).toHaveTextContent("1 tasks are still running");
    expect(warning).toHaveTextContent("task-9");
    const forceStop = within(warning).getByRole("button", {
      name: "Interrupt and stop",
    });
    expect(forceStop).toBeDisabled();
    finishRefresh(manager({ agent: runningService }));
    await waitFor(() => expect(forceStop).toBeEnabled());
    expect(api.stopAgentGatewayService).toHaveBeenCalledTimes(1);
    fireEvent.click(forceStop);
    await waitFor(() =>
      expect(api.stopAgentGatewayService).toHaveBeenLastCalledWith(true)
    );
  });

  it("restarts without asking when nothing is running", async () => {
    renderService();
    const restart = await screen.findByRole("button", { name: "Restart" });
    await waitFor(() => expect(restart).toBeEnabled());
    fireEvent.click(restart);
    expect(await screen.findByText("Service restarted")).toBeInTheDocument();
    expect(api.restartAgentGatewayService).toHaveBeenCalledWith(false);
  });

  it("starts a stopped service", async () => {
    const stoppedService = {
      ...overview().service,
      running: false,
    };
    vi.mocked(api.getAgentGatewayOverview).mockResolvedValue(
      overview({ service: stoppedService })
    );
    vi.mocked(api.getGatewayManagerStatus).mockResolvedValue(
      manager({ agent: stoppedService })
    );
    renderService();
    fireEvent.click(await screen.findByRole("button", { name: "Start" }));
    await waitFor(() =>
      expect(api.startAgentGatewayService).toHaveBeenCalledTimes(1)
    );
  });

  it("toggles auto-start and edits the service program", async () => {
    vi.mocked(api.getGatewayManagerStatus).mockResolvedValue(
      manager({ agent_auto_start: false })
    );
    renderService();
    const autoStart = await screen.findByRole("switch", {
      name: "Start with app",
    });
    expect(autoStart).not.toBeChecked();
    fireEvent.click(autoStart);
    await waitFor(() =>
      expect(api.setAgentGatewayAutoStart).toHaveBeenCalledWith(true)
    );

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByLabelText("Full path"), {
      target: { value: "/new/agentgate-serve" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(api.setAgentGatewayServePath).toHaveBeenCalledWith(
        "/new/agentgate-serve"
      )
    );
  });

  it("links running tasks to their details", async () => {
    const runningService = {
      ...overview().service,
      running_tasks: ["task-9"],
    };
    vi.mocked(api.getAgentGatewayOverview).mockResolvedValue(
      overview({ service: runningService })
    );
    vi.mocked(api.getGatewayManagerStatus).mockResolvedValue(
      manager({ agent: runningService })
    );
    renderService();
    expect(await screen.findByRole("link", { name: "task-9" })).toHaveAttribute(
      "href",
      "/agents?task=task-9"
    );
  });

  it("copies diagnostics", async () => {
    renderService();
    fireEvent.click(
      await screen.findByRole("button", { name: "Copy diagnostics" })
    );
    await waitFor(() =>
      expect(navigator.clipboard.writeText).toHaveBeenCalledWith("diag text")
    );
    expect(
      await screen.findByText("Copied. It contains no keys")
    ).toBeInTheDocument();
  });
});
