import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { SettingsApp } from "./SettingsApp";
const saved = vi.hoisted(() => ({ revision: 1, card_size: 4 }));
const ignored = vi.hoisted(() => [] as string[]);
const icons = vi.hoisted(() => vi.fn());
const patch = vi.hoisted(() => vi.fn());
const picker = vi.hoisted(() => vi.fn());
const preview = vi.hoisted(() => vi.fn());
const confirmCleanup = vi.hoisted(() => vi.fn());
const stats = vi.hoisted(() => vi.fn());
vi.mock("@/lib/theme", () => ({ applyStoredTheme: vi.fn() }));
const shortcuts = vi.hoisted(() => ({
  shortcutRecord: vi.fn(async () => ({ status: "ok", data: true })),
  shortcutCheck: vi.fn(),
  shortcutAction: vi.fn(async () => ({ status: "ok", data: null })),
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  Channel: class {
    constructor(public onmessage: (key: string) => void) {}
  },
}));
vi.mock("@/lib/bindings", () => ({
  commands: shortcuts,
  events: { clipboardPreferencesChanged: { listen: async () => () => {} } },
}));
vi.mock("./api", () => ({
  fetchClipboardSettings: async () => ({
    ...saved,
    card_width: 215,
    card_height: 132,
    panel_rows: 4,
    panel_height: 543,
    recording_enabled: true,
    max_entries: 300,
    max_bytes_mb: 100,
    retention_days: 7,
    ignored_apps: ignored,
    invoke_shortcut: "Control+Command+V",
  }),
  fetchPanelChrome: async () => ({
    columns: 6,
    row_height: 140,
    panel_width: 1512,
    panel_height: 543,
    visible_rows: 4,
  }),
  fetchStorageStats: async () =>
    stats() ?? {
      entry_count: 0,
      favorite_count: 0,
      billed_bytes: 0,
      disk_bytes: 0,
    },
  applyClipboardSettings: patch,
  pickIgnoredApplication: picker,
  fetchIgnoredAppIcons: icons,
  previewClipboardCleanup: preview,
  confirmClipboardCleanup: confirmCleanup,
}));
it("does not lower storage limits while a number is still being typed", async () => {
  render(<SettingsApp />);
  fireEvent.click(await screen.findByText("存储与清理"));
  const input = screen.getAllByRole("spinbutton")[0]!;
  fireEvent.change(input, { target: { value: "5" } });
  expect(patch).not.toHaveBeenCalled();
  fireEvent.change(input, { target: { value: "500" } });
  fireEvent.blur(input);
  await waitFor(() =>
    expect(patch).toHaveBeenCalledWith(
      expect.objectContaining({ max_entries: 500 })
    )
  );
});
it("edits ignored applications", async () => {
  render(<SettingsApp />);
  fireEvent.click(await screen.findByText("规则"));
  fireEvent.click(screen.getByRole("button", { name: "手动输入" }));
  const input = screen.getByLabelText("忽略应用");
  fireEvent.change(input, { target: { value: "Editor.app" } });
  fireEvent.blur(input);
  await waitFor(() =>
    expect(patch).toHaveBeenCalledWith(
      expect.objectContaining({ ignored_apps: ["Editor.app"] })
    )
  );
});
it("loads icons only in rules and removes only the selected application", async () => {
  ignored.push("Safari.app", "Mail.app");
  icons.mockResolvedValue({ "Safari.app": "data:image/png;base64,AAAA" });
  try {
    render(<SettingsApp />);
    const rules = await screen.findByText("规则");
    expect(icons).not.toHaveBeenCalled();
    fireEvent.click(rules);
    const remove = screen.getByRole("button", { name: "移除所选应用" });
    expect(remove).toBeDisabled();
    const app = screen.getByRole("button", { name: "Safari.app" });
    await waitFor(() =>
      expect(app.querySelector("img")).toHaveAttribute(
        "src",
        "data:image/png;base64,AAAA"
      )
    );
    fireEvent.click(app);
    expect(app).toHaveAttribute("aria-pressed", "true");
    expect(icons).toHaveBeenCalledTimes(1);
    await act(async () => fireEvent.click(remove));
    expect(patch).toHaveBeenLastCalledWith({
      expected_revision: 1,
      ignored_apps: ["Mail.app"],
    });
  } finally {
    ignored.length = 0;
  }
});
it("lists the macOS action key and submenu controls", async () => {
  render(<SettingsApp />);
  fireEvent.click(await screen.findByText("键盘快捷键"));
  expect(screen.getByText("退出搜索编辑，保留结果")).toBeVisible();
  expect(screen.getByText("退出类型选择，保留筛选")).toBeVisible();
  expect(screen.getByText(/⌘←.*⌘→/)).toBeVisible();
  expect(screen.getByText("⌃1 – ⌃9")).toBeVisible();
  expect(screen.queryByText(/⌥1/)).toBeNull();
  expect(screen.getByText("⌘↓")).toBeVisible();
  expect(screen.queryByText(/F10/)).toBeNull();
  expect(screen.getByText("展开或返回分组菜单")).toBeVisible();
});

it("previews seven sizes, saves once and restores custom dimensions", async () => {
  patch.mockClear();
  render(<SettingsApp />);
  const size = await screen.findByRole("slider", { name: "卡片大小" });
  expect(size).toHaveAttribute("max", "8");
  expect(size).toHaveValue("4");
  fireEvent.change(size, { target: { value: "2" } });
  fireEvent.change(size, { target: { value: "3" } });
  expect(patch).not.toHaveBeenCalled();
  fireEvent.pointerUp(size);
  await waitFor(() =>
    expect(patch).toHaveBeenCalledWith(
      expect.objectContaining({ card_size: 3 })
    )
  );
  expect(patch).toHaveBeenCalledTimes(1);
  fireEvent.change(size, { target: { value: "8" } });
  const width = screen.getByLabelText("卡片宽度");
  const height = screen.getByLabelText("卡片高度");
  expect(width).toHaveValue(215);
  expect(height).toHaveValue(132);
  fireEvent.change(width, { target: { value: "12" } });
  expect(screen.getByRole("button", { name: "保存尺寸" })).toBeDisabled();
  fireEvent.change(width, { target: { value: "238" } });
  fireEvent.change(height, { target: { value: "151" } });
  expect(patch).toHaveBeenCalledTimes(1);
  fireEvent.click(screen.getByRole("button", { name: "保存尺寸" }));
  await waitFor(() =>
    expect(patch).toHaveBeenLastCalledWith(
      expect.objectContaining({
        card_size: 8,
        card_width: 238,
        card_height: 151,
      })
    )
  );
});
it("resets size and height without deleting remembered dimensions", async () => {
  patch.mockClear();
  render(<SettingsApp />);
  fireEvent.click(await screen.findByRole("button", { name: "恢复默认大小" }));
  expect(patch).toHaveBeenCalledWith({
    expected_revision: 1,
    card_size: 4,
    panel_rows: 1,
    panel_height: 329,
  });
});
it("retains slider focus between consecutive keyboard adjustments", async () => {
  patch.mockClear();
  patch.mockImplementationOnce(async (change) => {
    saved.revision = 2;
    saved.card_size = change.card_size;
  });
  render(<SettingsApp />);
  const slider = await screen.findByRole("slider", { name: "卡片大小" });
  slider.focus();
  fireEvent.change(slider, { target: { value: "5" } });
  await act(async () => {
    fireEvent.keyUp(slider, { key: "ArrowRight" });
  });
  await waitFor(() => expect(patch).toHaveBeenCalledTimes(1));
  saved.revision = 1;
  saved.card_size = 4;
  expect(screen.getByRole("slider")).toHaveFocus();
});

it("separates group and paste actions and presents a single editable global shortcut", async () => {
  patch.mockClear();
  render(<SettingsApp />);
  fireEvent.click(await screen.findByText("键盘快捷键"));
  for (const [label, keys] of [
    ["历史记录", "⌘1"],
    ["收藏夹", "⌘2"],
    ["粘贴", "↵"],
    ["粘贴为纯文本", "⇧↵"],
  ] as const) {
    expect(
      screen.getByText(label).closest("tr")?.querySelector("kbd")
    ).toHaveTextContent(keys);
  }
  expect(screen.queryByText(/Control\+Command/)).toBeNull();
  expect(
    screen.getAllByRole("button", { name: "更改唤起快捷键" })
  ).toHaveLength(1);
});

async function openShortcut() {
  patch.mockClear();
  shortcuts.shortcutCheck.mockResolvedValue({ status: "ok", data: null });
  localStorage.setItem("agentgate_locale", "zh");
  render(<SettingsApp />);
  fireEvent.click(await screen.findByText("键盘快捷键"));
  fireEvent.click(screen.getByRole("button", { name: "更改唤起快捷键" }));
  const input = await screen.findByRole("textbox", { name: "录入快捷键" });
  expect(input).toHaveFocus();
  expect(shortcuts.shortcutRecord).toHaveBeenCalled();
  return input;
}

it.each([
  [{ key: "x", code: "KeyX", ctrlKey: true }, "Control+Command+X"],
  [{ key: "√", code: "KeyV", altKey: true }, "Command+Alt+V"],
] as const)("checks %o before saving it once", async (key, shortcut) => {
  const input = await openShortcut();
  fireEvent.keyDown(input, { ...key, metaKey: true });
  await screen.findByText("未检测到冲突");
  expect(patch).not.toHaveBeenCalled();
  await act(async () =>
    fireEvent.click(screen.getByRole("button", { name: "保存" }))
  );
  expect(patch).toHaveBeenCalledWith({
    expected_revision: 1,
    invoke_shortcut: shortcut,
    shortcut_takeover: false,
  });
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("can take over the saved key if another app registered it before startup", async () => {
  const input = await openShortcut();
  shortcuts.shortcutCheck.mockResolvedValueOnce({
    status: "ok",
    data: { owner: null, evidence: "unknown" },
  });
  fireEvent.keyDown(input, {
    key: "v",
    code: "KeyV",
    ctrlKey: true,
    metaKey: true,
  });
  expect(await screen.findByRole("alert")).toHaveTextContent("接管");
  await act(async () =>
    fireEvent.click(screen.getByRole("button", { name: "保存" }))
  );
  expect(patch).toHaveBeenCalledWith({
    expected_revision: 1,
    invoke_shortcut: "Control+Command+V",
    shortcut_takeover: true,
  });
});

it("checks Space and takes over an external shortcut with one save, keeping errors in the dialog", async () => {
  const input = await openShortcut();
  shortcuts.shortcutCheck.mockResolvedValueOnce({
    status: "ok",
    data: { owner: "Example", evidence: "configured" },
  });
  fireEvent.keyDown(input, {
    key: " ",
    code: "Space",
    ctrlKey: true,
    altKey: true,
  });
  expect(await screen.findByRole("alert")).toHaveTextContent(
    /Example.*接管.*剪贴板/
  );
  expect(input).toHaveValue("⌃⌥空格");
  patch.mockRejectedValueOnce(new Error("权限不足"));
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  expect(await screen.findByText(/权限不足/)).toBeVisible();
  expect(screen.getByRole("dialog")).toBeVisible();
  expect(patch).toHaveBeenCalledTimes(1);
  expect(patch).toHaveBeenCalledWith({
    expected_revision: 1,
    invoke_shortcut: "Control+Alt+Space",
    shortcut_takeover: true,
  });
});

it("does not steal the screenshot shortcut, and releases the recorder on cancel", async () => {
  const input = await openShortcut();
  shortcuts.shortcutCheck.mockResolvedValueOnce({
    status: "ok",
    data: { owner: "MuxLayer 截图", evidence: "registered" },
  });
  fireEvent.keyDown(input, {
    key: "a",
    code: "KeyA",
    metaKey: true,
    shiftKey: true,
  });
  expect(await screen.findByRole("alert")).toHaveTextContent("MuxLayer 截图");
  expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
  shortcuts.shortcutAction.mockClear();
  fireEvent.keyDown(input, { key: "Escape" });
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(shortcuts.shortcutAction).toHaveBeenCalledWith("end_recording");
  expect(patch).not.toHaveBeenCalled();
});

it("picks an application without replacing manual rules, cancel makes no change", async () => {
  patch.mockClear();
  picker.mockResolvedValueOnce(null).mockResolvedValueOnce("Mail.app");
  render(<SettingsApp />);
  fireEvent.click(await screen.findByText("规则"));
  expect(picker).not.toHaveBeenCalled();
  const choose = screen.getByRole("button", { name: "选择应用" });
  await act(async () => fireEvent.click(choose));
  expect(patch).not.toHaveBeenCalled();
  await act(async () => fireEvent.click(choose));
  expect(patch).toHaveBeenCalledWith({
    expected_revision: 1,
    ignored_apps: ["Mail.app"],
  });
});

it("previews older deletions inline, excludes favorites and consumes the confirmed token once", async () => {
  preview.mockResolvedValue({
    token: "token",
    affected_entries: 3,
    affected_favorites: 0,
  });
  confirmCleanup.mockResolvedValue({});
  render(<SettingsApp />);
  fireEvent.click(await screen.findByText("存储与清理"));
  const range = screen.getByRole("combobox", { name: "清理范围" });
  expect(range).toHaveDisplayValue("保留今天");
  fireEvent.change(range, { target: { value: "older_than_10m" } });
  expect(preview).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "预览清理" }));
  await screen.findByRole("button", { name: "删除 3 条" });
  expect(preview).toHaveBeenCalledWith("older_than_10m", false);
  expect(confirmCleanup).not.toHaveBeenCalled();
  expect(screen.getByText(/将删除 10 分钟前/)).toBeVisible();
  fireEvent.click(screen.getByRole("button", { name: "取消" }));
  expect(confirmCleanup).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "预览清理" }));
  fireEvent.click(await screen.findByRole("button", { name: "删除 3 条" }));
  expect(confirmCleanup).toHaveBeenCalledExactlyOnceWith("token");
  expect(await screen.findByText("已删除 3 条记录")).toBeVisible();
});
it("reports empty selection and native cleanup errors without deleting anything", async () => {
  preview
    .mockResolvedValueOnce({ token: "none", affected_entries: 0 })
    .mockRejectedValueOnce({ message: "历史已更新" });
  render(<SettingsApp />);
  fireEvent.click(await screen.findByText("存储与清理"));
  fireEvent.click(screen.getByRole("button", { name: "预览清理" }));
  expect(await screen.findByText(/今天之前没有可删除的记录/)).toBeVisible();
  fireEvent.change(screen.getByRole("combobox", { name: "清理范围" }), {
    target: { value: "all" },
  });
  fireEvent.click(screen.getByRole("button", { name: "预览清理" }));
  expect(await screen.findByText("历史已更新")).toBeVisible();
});

it("discards the deletion confirmation when the retention range changes", async () => {
  preview.mockResolvedValueOnce({ token: "old", affected_entries: 5 });
  render(<SettingsApp />);
  fireEvent.click(await screen.findByText("存储与清理"));
  fireEvent.click(screen.getByRole("button", { name: "预览清理" }));
  await screen.findByRole("button", { name: "删除 5 条" });
  fireEvent.change(screen.getByRole("combobox", { name: "清理范围" }), {
    target: { value: "older_than_1h" },
  });
  expect(screen.queryByRole("button", { name: "删除 5 条" })).toBeNull();
  expect(screen.getByRole("button", { name: "预览清理" })).toBeEnabled();
});

it.each([5, 15, 30])(
  "previews copies older than %i days without changing retention or including favorites",
  async (days) => {
    patch.mockClear();
    preview.mockResolvedValueOnce({ token: "days", affected_entries: 2 });
    render(<SettingsApp />);
    fireEvent.click(await screen.findByText("存储与清理"));
    const range = screen.getByRole("combobox", { name: "清理范围" });
    const option = screen.getByRole("option", { name: `保留最近 ${days} 天` });
    fireEvent.change(range, {
      target: { value: option.getAttribute("value") },
    });
    fireEvent.click(screen.getByRole("button", { name: "预览清理" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      `${days} 天前的 2 条记录`
    );
    expect(preview).toHaveBeenLastCalledWith(`older_than_${days}d`, false);
    expect(patch).not.toHaveBeenCalled();
  }
);

it("reports storage failures while recording is enabled", async () => {
  stats.mockRejectedValueOnce({ message: "数据库读取失败" });
  render(<SettingsApp />);
  fireEvent.click(await screen.findByText("存储与清理"));
  expect(await screen.findByText(/数据库读取失败/)).toBeVisible();
});

it("explains local plaintext storage and warns that reset also removes favorites and groups", async () => {
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
  try {
    render(<SettingsApp />);
    expect(await screen.findByText(/本地.*明文保存/)).toBeVisible();
    fireEvent.click(screen.getByText("存储与清理"));
    expect(screen.queryByText(/加密密钥/)).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "重置" }));
    expect(confirm).toHaveBeenCalledWith(expect.stringContaining("当前版本"));
    expect(screen.getByText(/当前版本.*磁盘/)).toBeVisible();
    expect(confirm).toHaveBeenCalledWith(
      expect.stringMatching(/历史.*收藏.*分组.*无法恢复/)
    );
    expect(confirm).not.toHaveBeenCalledWith(expect.stringContaining("密钥"));
  } finally {
    confirm.mockRestore();
  }
});
