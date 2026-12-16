import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { I18nProvider } from "@/lib/i18n";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "@/lib/api";
import { renderPage } from "@/components/test-utils";
import { appendTemplate } from "./extensions/instructions/TemplatesDialog";
import { Instructions } from "./Instructions";

vi.mock("@/lib/api");

const status = (
  scope: api.InstructionsScope,
  content = "# 规则\n旧的一行",
  fingerprint = "v1"
): api.InstructionsStatus => ({
  scope,
  path: `/home/${scope}.md`,
  exists: true,
  content,
  size_bytes: content.length,
  fingerprint,
});
const open = () => renderPage(<Instructions />, { path: "/instructions" });
const editor = () => screen.findByRole("textbox", { name: "指令内容" });
const write = async (value: string) =>
  fireEvent.change(await editor(), { target: { value } });
const click = (name: string) =>
  fireEvent.click(screen.getByRole("button", { name }));

describe("Instructions", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(api.readGlobalInstructions).mockImplementation(async (scope) =>
      status(scope)
    );
    vi.mocked(api.writeGlobalInstructions).mockImplementation(
      async (scope, content) => status(scope, content, "v2")
    );
    vi.mocked(api.listInstructionsTemplates).mockResolvedValue([
      {
        id: "a",
        title: "简洁回答",
        description: "少废话",
        category: "general",
        scopes: ["claude"],
        content: "先给结论",
      },
    ]);
  });

  it("显示文件位置和内容，保存时带上编辑时的版本", async () => {
    open();
    expect(await editor()).toHaveValue("# 规则\n旧的一行");
    expect(screen.getByText("/home/claude_global.md")).toBeVisible();
    expect(screen.getByRole("button", { name: "保存指令" })).toBeDisabled();
    await write("新内容");
    click("保存指令");
    expect(await screen.findByText(/已保存/)).toBeVisible();
    expect(api.writeGlobalInstructions).toHaveBeenCalledWith(
      "claude_global",
      "新内容",
      "v1"
    );
  });

  it("从别处跳回默认工具时，没保存的修改也先问", async () => {
    const router = createMemoryRouter(
      [
        {
          path: "/instructions",
          element: (
            <I18nProvider>
              <Instructions />
            </I18nProvider>
          ),
        },
      ],
      { initialEntries: ["/instructions?scope=codex_global"] }
    );
    render(<RouterProvider router={router} />);
    await write("改了");
    await act(async () => {
      await router.navigate("/instructions");
    });
    expect(await screen.findByText("放弃没保存的修改？")).toBeVisible();
    click("继续编辑");
    expect(await editor()).toHaveValue("改了");
  });

  it("有没保存的修改时切换工具要先确认", async () => {
    open();
    await write("改了");
    click("Codex");
    expect(await screen.findByText("放弃没保存的修改？")).toBeVisible();
    expect(api.readGlobalInstructions).not.toHaveBeenCalledWith("codex_global");
    fireEvent.click(
      within(screen.getByRole("dialog")).getByRole("button", {
        name: "放弃修改",
      })
    );
    await waitFor(() =>
      expect(api.readGlobalInstructions).toHaveBeenCalledWith("codex_global")
    );
  });

  it("文件被别处改过时先看差异，再决定用哪份", async () => {
    vi.mocked(api.writeGlobalInstructions).mockRejectedValueOnce({
      code: "INSTRUCTIONS_CHANGED",
      message: "changed",
    });
    open();
    await write("# 规则\n我的一行");
    vi.mocked(api.readGlobalInstructions).mockResolvedValue(
      status("claude_global", "# 规则\n别人的一行", "v9")
    );
    click("保存指令");
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText("别人的一行")).toBeVisible();
    expect(within(dialog).getByText("我的一行")).toBeVisible();
    expect(await editor()).toHaveValue("# 规则\n我的一行");

    fireEvent.click(within(dialog).getByRole("button", { name: "用我的覆盖" }));
    await waitFor(() =>
      expect(api.writeGlobalInstructions).toHaveBeenLastCalledWith(
        "claude_global",
        "# 规则\n我的一行",
        "v9"
      )
    );
  });

  it("切回窗口发现文件变了：没改动就更新，有改动只提醒", async () => {
    open();
    await editor();
    vi.mocked(api.readGlobalInstructions).mockResolvedValue(
      status("claude_global", "外面改的", "v5")
    );
    fireEvent.focus(window);
    await waitFor(async () => expect(await editor()).toHaveValue("外面改的"));
    await write("我在写");
    vi.mocked(api.readGlobalInstructions).mockResolvedValue(
      status("claude_global", "又改了", "v6")
    );
    fireEvent.focus(window);
    expect(await screen.findByText(/刚被别的程序改过/)).toBeVisible();
    expect(await editor()).toHaveValue("我在写");
  });

  it("读不出来时不给编辑，免得盖掉原文件", async () => {
    vi.mocked(api.readGlobalInstructions).mockRejectedValue({
      message: "没有权限",
    });
    open();
    expect(await screen.findByText("读不到这份指令")).toBeVisible();
    expect(screen.queryByRole("textbox")).toBeNull();
  });

  it("模板先预览、再放进编辑框，点保存才写文件", async () => {
    open();
    await editor();
    click("插入模板");
    expect(await screen.findByText("先给结论")).toBeVisible();
    click("加到末尾");
    expect(await editor()).toHaveValue("# 规则\n旧的一行\n\n---\n\n先给结论");
    expect(api.writeGlobalInstructions).not.toHaveBeenCalled();
    expect(appendTemplate("  ", "模板")).toBe("模板");
  });

  it("从备份恢复前列出会改哪份，空的那份不动", async () => {
    open();
    await editor();
    const file = new File(
      [JSON.stringify({ version: 1, claude: "备份内容", codex: "" })],
      "b.json"
    );
    fireEvent.change(screen.getByLabelText("从备份文件恢复…"), {
      target: { files: [file] },
    });
    const dialog = await screen.findByRole("dialog");
    expect(await within(dialog).findByText("备份内容")).toBeVisible();
    expect(api.writeGlobalInstructions).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "恢复" }));
    expect(await within(dialog).findByText("已恢复")).toBeVisible();
    expect(api.writeGlobalInstructions).toHaveBeenCalledTimes(1);
    expect(api.writeGlobalInstructions).toHaveBeenCalledWith(
      "claude_global",
      "备份内容",
      "v1"
    );
  });
});
