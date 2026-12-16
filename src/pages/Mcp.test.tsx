import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "@/lib/api";
import { restoreClientHistory } from "@/lib/clientRestore";
import { renderPage } from "@/components/test-utils";
import type {
  ClientId,
  McpCell,
  McpChangeRequest,
  McpMatrix,
  McpTargetPreview,
} from "@/lib/bindings";
import { Mcp } from "./Mcp";

vi.mock("@/lib/api");
vi.mock("@/lib/clientRestore", () => ({ restoreClientHistory: vi.fn() }));

const cell = (client: ClientId, over: Partial<McpCell> = {}): McpCell => ({
  client,
  scope: { kind: "user" },
  transport: "stdio",
  command: "npx",
  args: ["server-fs"],
  cwd: null,
  url: null,
  headers: [],
  env: [],
  is_enabled: true,
  extra_fields: [],
  variant: 0,
  issues: [],
  ...over,
});
const remote = (client: ClientId, variant: number, url: string) =>
  cell(client, {
    transport: "http",
    command: "",
    args: [],
    url,
    variant,
    headers: [{ key: "Authorization", value: "Bear****9f3a", is_secret: true }],
  });
const column = (client: ClientId, display_name: string) => ({
  client,
  display_name,
  config_path: `/home/${client}.json`,
  config_exists: true,
  supports_project_scope: false,
  supports_enabled: true,
  read_error: null,
});
const matrix = (): McpMatrix => ({
  clients: [
    column("claude_code", "Claude Code"),
    column("codex", "Codex"),
    {
      ...column("gemini", "Gemini CLI"),
      read_error: {
        code: "X",
        message: "第 3 行写错了",
        detail: null,
        suggestion: null,
      },
    },
  ],
  servers: [
    {
      name: "filesystem",
      cells: [cell("codex")],
      is_consistent: true,
      differing_fields: [],
      missing_clients: ["claude_code"],
    },
    {
      name: "github",
      cells: [
        remote("claude_code", 0, "https://new.example/mcp"),
        remote("codex", 1, "https://old.example/mcp"),
      ],
      is_consistent: false,
      differing_fields: ["url"],
      missing_clients: [],
    },
  ],
});
const preview = (
  client: ClientId,
  over: Partial<McpTargetPreview> = {}
): McpTargetPreview => ({
  client,
  config_path: `/home/${client}.json`,
  changes: [
    { key: "k", kind: "added", before: null, after: "v", is_secret: false },
  ],
  notices: [],
  fingerprint: `print-${client}`,
  error: null,
  ...over,
});

const open = (route = "/mcp") => renderPage(<Mcp />, { path: "/mcp", route });
const click = (name: string | RegExp) =>
  fireEvent.click(screen.getByRole("button", { name }));
const type = (label: string, value: string) =>
  fireEvent.change(screen.getByLabelText(label), { target: { value } });

describe("Mcp", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(api.getMcpMatrix).mockResolvedValue(matrix());
    vi.mocked(api.previewMcpChange).mockResolvedValue([preview("codex")]);
    vi.mocked(api.executeMcpChange).mockResolvedValue([
      { client: "codex", outcome: { state: "written", undo_history_id: "h1" } },
    ]);
  });

  it("同名但内容不同会标出来，读不了的工具不当成没有", async () => {
    open();
    const github = (await screen.findByText("github")).closest("li")!;
    expect(within(github).getByText("内容不一样")).toBeVisible();
    expect(within(github).getByText("版本 A")).toBeVisible();
    expect(within(github).getByText("版本 B")).toBeVisible();
    expect(within(github).getByText("读不出来")).toBeVisible();
    expect(screen.getByText(/第 3 行写错了/)).toBeVisible();
    const filesystem = screen.getByText("filesystem").closest("li")!;
    expect(within(filesystem).queryByText("内容不一样")).toBeNull();
  });

  it("能按名字搜，配置里确定的问题会标出来并说明", async () => {
    const value = matrix();
    value.servers[0].cells = [
      cell("codex", { command: "/gone/fs", issues: ["command_not_found"] }),
    ];
    vi.mocked(api.getMcpMatrix).mockResolvedValue(value);
    renderPage(<Mcp />);
    expect(await screen.findByText("有问题")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "filesystem" }));
    expect(await screen.findByText(/这个路径下没有程序/)).toBeVisible();
    const search = screen.getByRole("searchbox", { name: "搜索服务器" });
    fireEvent.change(search, { target: { value: "GITH" } });
    expect(screen.queryByRole("button", { name: "filesystem" })).toBeNull();
    expect(screen.getByRole("button", { name: "github" })).toBeVisible();
    fireEvent.change(search, { target: { value: "zzz" } });
    expect(screen.getByText("没有找到「zzz」")).toBeVisible();
  });

  it("只看有问题的：没问题的收起来，再点一次恢复", async () => {
    open();
    await screen.findByText("github");
    click("只看有问题的");
    expect(screen.queryByRole("button", { name: "filesystem" })).toBeNull();
    expect(screen.getByRole("button", { name: "github" })).toBeVisible();
    click("只看有问题的");
    expect(screen.getByRole("button", { name: "filesystem" })).toBeVisible();
  });

  it("按工具筛选，行上的编辑、同步、删除都还在", async () => {
    open();
    const row = (await screen.findByText("filesystem")).closest("li")!;
    fireEvent.click(within(row).getByRole("button", { name: "编辑" }));
    expect(
      await screen.findByRole("complementary", { name: "filesystem" })
    ).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "关闭" }));

    fireEvent.click(
      within(screen.getByText("filesystem").closest("li")!).getByRole(
        "button",
        { name: "同步" }
      )
    );
    expect(
      await screen.findByRole("dialog", { name: "同步 filesystem" })
    ).toBeVisible();
    fireEvent.click(
      within(screen.getByRole("dialog")).getByRole("button", { name: "取消" })
    );

    fireEvent.click(
      within(screen.getByText("filesystem").closest("li")!).getByRole(
        "button",
        { name: "删除 filesystem" }
      )
    );
    expect(
      await screen.findByRole("dialog", { name: "删除 filesystem" })
    ).toBeVisible();
    fireEvent.click(
      within(screen.getByRole("dialog")).getByRole("button", { name: "取消" })
    );

    click("Claude Code");
    expect(screen.queryByRole("button", { name: "filesystem" })).toBeNull();
    expect(screen.getByRole("button", { name: "github" })).toBeVisible();
    click("Gemini CLI");
    expect(await screen.findByText("Gemini CLI里还没有服务器")).toBeVisible();
  });

  it("粘贴别处的配置时直接说清楚，不送去后端", async () => {
    open();
    await screen.findByText("github");
    click("导入…");
    type(
      "粘贴导出的内容，或选一个文件",
      '{"mcpServers":{"a":{"command":"x"}}}'
    );
    click("看看会改什么");
    expect(
      within(screen.getByRole("dialog")).getByRole("alert")
    ).toHaveTextContent("这不是 MuxLayer 导出的内容");
    expect(api.previewMcpChange).not.toHaveBeenCalled();
  });

  it("详情里并排列出差异、网址和打码的请求头", async () => {
    open("/mcp?server=github");
    const detail = await screen.findByRole("complementary", { name: "github" });
    expect(
      within(detail).getAllByText("https://old.example/mcp").length
    ).toBeGreaterThan(0);
    expect(
      within(detail).getAllByText(/Bear\*\*\*\*9f3a/).length
    ).toBeGreaterThan(0);
  });

  it("没有服务器和读取失败是两种画面", async () => {
    vi.mocked(api.getMcpMatrix).mockRejectedValueOnce({ message: "坏了" });
    open();
    expect(await screen.findByText("读不到 MCP 配置")).toBeVisible();
    vi.mocked(api.getMcpMatrix).mockResolvedValue({
      ...matrix(),
      servers: [],
    });
    click("重试");
    expect(await screen.findByText("还没有 MCP 服务器")).toBeVisible();
  });

  it("添加时必须勾选工具，先看改动再写，写入带指纹", async () => {
    open();
    await screen.findByText("github");
    click("添加服务");
    type("名称", "fetch");
    type("命令", "uvx");
    click("看看会改什么");
    expect(screen.getByText("至少选一个")).toBeVisible();
    expect(api.previewMcpChange).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("checkbox", { name: /Codex/ }));
    click("看看会改什么");
    await waitFor(() => expect(api.previewMcpChange).toHaveBeenCalled());
    const request = vi.mocked(api.previewMcpChange).mock.calls[0][0];
    expect(request).toMatchObject({
      kind: "upsert",
      location: { client: "codex", scope: { kind: "user" } },
      name: "fetch",
      draft: { transport: "stdio", command: "uvx" },
    });
    expect(api.executeMcpChange).not.toHaveBeenCalled();

    fireEvent.click(await screen.findByRole("button", { name: "写入" }));
    expect(await screen.findByText(/都写好了/)).toBeVisible();
    expect(api.executeMcpChange).toHaveBeenCalledWith(request, [
      { client: "codex", fingerprint: "print-codex" },
    ]);
  });

  it("编辑保留打码的密钥原文，改名走一次性的重命名", async () => {
    open("/mcp?server=github");
    await screen.findByRole("complementary", { name: "github" });
    click(/编辑 Codex/);
    type("名称", "github-old");
    click("看看会改什么");
    await waitFor(() => expect(api.previewMcpChange).toHaveBeenCalled());
    expect(api.previewMcpChange).toHaveBeenCalledWith(
      expect.objectContaining({
        kind: "rename",
        name: "github",
        new_name: "github-old",
        draft: expect.objectContaining({
          url: "https://old.example/mcp",
          headers: [{ key: "Authorization", value: "Bear****9f3a" }],
        }),
      })
    );
  });

  it("改成已有的名字会被拦下，不去碰配置", async () => {
    open("/mcp?server=filesystem");
    await screen.findByRole("complementary", { name: "filesystem" });
    click(/编辑 Codex/);
    type("名称", "github");
    click("看看会改什么");
    expect(screen.getByText(/已经有叫这个名字的服务器/)).toBeVisible();
    expect(api.previewMcpChange).not.toHaveBeenCalled();
  });

  it("部分失败时逐个显示成败，成功的可以撤销", async () => {
    const clientOf = (request: McpChangeRequest) =>
      request.kind === "delete" ? request.location.client : "gemini";
    vi.mocked(api.previewMcpChange).mockImplementation(async (request) => [
      preview(clientOf(request)),
    ]);
    vi.mocked(api.executeMcpChange).mockImplementation(async (request) => {
      const client = clientOf(request);
      if (client === "claude_code") {
        return [
          { client, outcome: { state: "written", undo_history_id: "h9" } },
        ];
      }
      const error = {
        code: "IO",
        message: "磁盘满了",
        detail: null,
        suggestion: null,
      };
      return [{ client, outcome: { state: "failed", error } }];
    });
    open("/mcp?server=github");
    await screen.findByRole("complementary", { name: "github" });
    click("删除…");
    for (const box of screen.getAllByRole("checkbox")) fireEvent.click(box);
    click("看看会改什么");
    fireEvent.click(await screen.findByRole("button", { name: "写入" }));
    expect(await screen.findByText(/1 个成功，1 个没写入/)).toBeVisible();
    expect(
      within(screen.getByRole("region", { name: "Codex" })).getByText(
        "磁盘满了"
      )
    ).toBeVisible();

    click("撤销写入");
    await waitFor(() =>
      expect(restoreClientHistory).toHaveBeenCalledWith("h9")
    );
    expect(await screen.findByText("已恢复到改动前")).toBeVisible();
  });

  it("写入前配置被别的程序改过，重新对比再确认", async () => {
    vi.mocked(api.executeMcpChange).mockRejectedValueOnce({
      code: "MCP_CONFIG_CHANGED",
      message: "changed",
    });
    open("/mcp?server=filesystem");
    await screen.findByRole("complementary", { name: "filesystem" });
    click("删除…");
    click("看看会改什么");
    fireEvent.click(await screen.findByRole("button", { name: "写入" }));
    expect(await screen.findByText(/刚被别的程序改过/)).toBeVisible();
    expect(await screen.findByRole("button", { name: "写入" })).toBeEnabled();
  });

  it("导出默认不含密钥，打开后说明风险", async () => {
    vi.mocked(api.exportMcpServers).mockResolvedValue("{}");
    vi.mocked(api.saveExportFile).mockResolvedValue("/home/Downloads/x.json");
    open();
    await screen.findByText("github");
    click("备份");
    expect(screen.getByText(/不含密钥/)).toBeVisible();
    fireEvent.click(screen.getByRole("switch", { name: "包含密钥" }));
    expect(screen.getByText(/明文密钥/)).toBeVisible();
    click("存到「下载」");
    await waitFor(() =>
      expect(api.exportMcpServers).toHaveBeenCalledWith(true)
    );
    expect(api.saveExportFile).toHaveBeenCalledWith(
      expect.stringContaining("with-secrets"),
      "{}"
    );
  });
});
