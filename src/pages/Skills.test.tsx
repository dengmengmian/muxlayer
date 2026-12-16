import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "@/lib/api";
import { renderPage } from "@/components/test-utils";
import type { Skill, SkillSource } from "@/lib/bindings";
import { Skills } from "./Skills";

vi.mock("@/lib/api");

const skill = (
  id: string,
  source: string,
  over: Partial<Skill> = {}
): Skill => ({
  id,
  source,
  name: id,
  description: "Local skill",
  enabled: true,
  path: `/tmp/${source}/${id}`,
  link_target: null,
  applicable_clients: ["codex"],
  read_error: null,
  ...over,
});
const source = (
  name: string,
  over: Partial<SkillSource> = {}
): SkillSource => ({
  source: name,
  path: `/tmp/${name}`,
  state: "readable",
  error: null,
  applicable_clients: [],
  ...over,
});
const open = () => renderPage(<Skills />, { path: "/skills" });
const pickBackup = (text: string) =>
  fireEvent.change(
    screen.getByLabelText("从备份恢复…", { selector: "input" }),
    { target: { files: [new File([text], "b.json")] } }
  );

describe("Skills", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(api.getSkillsOverview).mockResolvedValue({
      sources: [
        source("claude"),
        source("codex"),
        source("opencode"),
        source("gemini", { state: "unreadable", error: "没有权限" }),
      ],
      skills: [
        skill("writer", "claude"),
        skill("reviewer", "codex", { link_target: "/shared/reviewer" }),
        skill("search", "opencode"),
        skill("summarize", "gemini"),
      ],
    });
  });

  it("列出技能、读不了的目录，详情显示工具和位置", async () => {
    open();
    fireEvent.click(await screen.findByRole("button", { name: "reviewer" }));
    expect(screen.getByText(/读不了 \/tmp\/gemini/)).toBeVisible();
    const detail = screen.getByRole("complementary", { name: "reviewer" });
    expect(within(detail).getByText("/tmp/codex/reviewer")).toBeVisible();
    expect(within(detail).getByText("/shared/reviewer")).toBeVisible();
    expect(within(detail).getAllByText("Codex").length).toBeGreaterThan(0);
  });

  it("OpenCode 和 Gemini 也能筛选，也能作为安装位置", async () => {
    open();
    await screen.findByText("writer");
    fireEvent.click(screen.getByRole("button", { name: "Gemini CLI" }));
    expect(screen.getByText("summarize")).toBeVisible();
    expect(screen.queryByText("writer")).toBeNull();
    expect(screen.queryByText("search")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "OpenCode" }));
    expect(screen.getByText("search")).toBeVisible();
    expect(screen.queryByText("summarize")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "导入 ZIP" }));
    expect(screen.getByRole("option", { name: "OpenCode" })).toBeVisible();
    expect(screen.getByRole("option", { name: "Gemini CLI" })).toBeVisible();
  });

  it("恢复备份时说清楚跳过了哪些、为什么", async () => {
    vi.mocked(api.importSkills).mockResolvedValue({
      imported: [skill("fresh", "codex")],
      skipped: [
        {
          source: "claude",
          name: "writer",
          reason: "already_exists",
          error: null,
        },
      ],
    });
    open();
    await screen.findByText("writer");
    pickBackup("{}");
    const result = await screen.findByRole("dialog", { name: "恢复结果" });
    expect(within(result).getByText("fresh")).toBeVisible();
    expect(within(result).getByText("跳过了 1 个")).toBeVisible();
    expect(within(result).getByText("已经有同名的，没有覆盖")).toBeVisible();
  });

  it("停用失败时开关保持原样并说明原因", async () => {
    vi.mocked(api.setSkillEnabled).mockRejectedValue({ message: "文件被占用" });
    open();
    const toggle = await screen.findByRole("button", { name: "停用 writer" });
    fireEvent.click(toggle);
    expect(await screen.findByText("文件被占用")).toBeVisible();
    expect(toggle).toHaveTextContent("停用");
    expect(api.setSkillEnabled).toHaveBeenCalledWith("claude", "writer", false);
  });

  it("删除前确认，快捷方式只删快捷方式", async () => {
    vi.mocked(api.deleteSkill).mockResolvedValue(true);
    open();
    fireEvent.click(await screen.findByRole("button", { name: "reviewer" }));
    fireEvent.click(screen.getByRole("button", { name: "删除…" }));
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText(/只删除快捷方式/)).toBeVisible();
    expect(api.deleteSkill).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "删除" }));
    await waitFor(() =>
      expect(api.deleteSkill).toHaveBeenCalledWith("codex", "reviewer")
    );
  });

  it("行上的删除也先确认", async () => {
    vi.mocked(api.deleteSkill).mockResolvedValue(true);
    open();
    await screen.findByText("writer");
    fireEvent.click(screen.getByRole("button", { name: "删除 writer" }));
    const dialog = screen.getByRole("dialog");
    expect(
      within(dialog).getByText(/会删除 \/tmp\/claude\/writer/)
    ).toBeVisible();
    fireEvent.click(within(dialog).getByRole("button", { name: "删除" }));
    await waitFor(() =>
      expect(api.deleteSkill).toHaveBeenCalledWith("claude", "writer")
    );
  });
});
