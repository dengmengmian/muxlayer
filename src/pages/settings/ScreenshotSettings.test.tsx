import {
  act,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { renderPage } from "@/components/test-utils";
import { SettingsHome } from "../SettingsHome";

const ipc = vi.hoisted(() => ({
  settings: vi.fn(),
  action: vi.fn(),
  shortcut: vi.fn(),
  record: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  Channel: class {
    constructor(public onmessage: (key: string) => void) {}
  },
}));
vi.mock("@/lib/bindings", async (original) => {
  const bindings = await original<typeof import("@/lib/bindings")>();
  return {
    ...bindings,
    commands: {
      ...bindings.commands,
      screenshotSettings: ipc.settings,
      screenshotAction: ipc.action,
      shortcutAction: ipc.action,
      shortcutCheck: ipc.shortcut,
      shortcutRecord: ipc.record,
    },
  };
});
const defaults = {
  enabled: false,
  shortcut: "Control+Command+A",
  takeover: false,
  smart_window: true,
  magnifier: true,
  dimensions: true,
  cursor: false,
  remember_style: true,
  copy_on_save: true,
  directory: "",
  format: "png",
};
beforeEach(() => {
  vi.clearAllMocks();
  ipc.shortcut.mockResolvedValue(free);
  ipc.record.mockResolvedValue({ status: "ok", data: true });
  ipc.action.mockResolvedValue({ status: "ok", data: null });
  ipc.settings.mockImplementation(async (update) => ({
    status: "ok",
    data: {
      settings: update ?? defaults,
      platform: "macos",
      authorized: false,
      error: null,
    },
  }));
});
function open() {
  renderPage(<SettingsHome />, {
    path: "/settings/:section/*",
    route: "/settings/screenshot",
  });
}
it("截图入口随编译开关显示，未编译时旧链接导向通用设置", async () => {
  if (__SCREENSHOT_ENABLED__) {
    open();
    expect(await screen.findByRole("link", { name: "截图" })).toBeVisible();
    return;
  }
  open();
  expect(await screen.findByRole("link", { name: "通用" })).toHaveAttribute(
    "aria-current",
    "page"
  );
  expect(screen.queryByRole("link", { name: "截图" })).toBeNull();
  expect(ipc.settings).not.toHaveBeenCalled();
});

const screenshotTest = it.runIf(__SCREENSHOT_ENABLED__);
screenshotTest("在主设置内开关截图，不主动请求录屏或打开独立窗口", async () => {
  open();
  expect(screen.getByRole("link", { name: "截图" })).toHaveAttribute(
    "aria-current",
    "page"
  );
  const toggle = await screen.findByRole("switch", { name: "启用截图" });
  expect(toggle).not.toBeChecked();
  fireEvent.click(toggle);
  await waitFor(() => expect(toggle).toBeChecked());
  expect(ipc.settings).toHaveBeenCalledWith({ ...defaults, enabled: true });
  expect(ipc.action).not.toHaveBeenCalled();
  expect(screen.getByRole("switch", { name: "显示放大镜" })).toBeChecked();
  fireEvent.click(toggle);
  await waitFor(() => expect(toggle).not.toBeChecked());
});
async function editShortcut() {
  open();
  fireEvent.click(await screen.findByRole("button", { name: "更改快捷键" }));
  return within(screen.getByRole("dialog", { name: "截图快捷键" }));
}

const free = { status: "ok", data: null };
const unknown = {
  status: "ok",
  data: { owner: null, evidence: "unknown" },
};
const configured = {
  owner: "Example Capture",
  evidence: "configured",
};
function press(code: string, keys: KeyboardEventInit = {}) {
  const field = screen.getByRole("textbox", { name: "录入快捷键" });
  fireEvent.keyDown(field, { code, key: code, ...keys });
  return field;
}

screenshotTest(
  "直接按下被占用的组合键只检查，退出后恢复系统快捷键",
  async () => {
    const dialog = await editShortcut();
    const field = dialog.getByRole("textbox", { name: "录入快捷键" });
    expect(field).toHaveAttribute("readonly");
    expect(field).toHaveFocus();
    expect(ipc.record).toHaveBeenCalledTimes(1);
    press("MetaLeft", { metaKey: true, key: "Meta" });
    press("ShiftLeft", { metaKey: true, shiftKey: true, key: "Shift" });
    expect(field).toHaveValue("⌘⇧");
    expect(ipc.shortcut).not.toHaveBeenCalled();
    ipc.shortcut.mockResolvedValueOnce(unknown);
    press("KeyA", { metaKey: true, shiftKey: true });
    expect(await dialog.findByRole("alert")).toHaveTextContent("无法确定");
    expect(field).toHaveValue("⌘⇧A");
    expect(ipc.shortcut).toHaveBeenCalledWith("Command+Shift+A");
    expect(dialog.queryByRole("button", { name: /解绑|停用/ })).toBeNull();
    expect(dialog.getByRole("button", { name: "保存" })).toBeEnabled();
    expect(ipc.action).not.toHaveBeenCalledWith("start");
    fireEvent.click(dialog.getByRole("button", { name: "重新录入" }));
    expect(field).toHaveFocus();
    expect(field).toHaveValue("");
    press("KeyJ", { metaKey: true, shiftKey: true });
    const save = dialog.getByRole("button", { name: "保存" });
    await waitFor(() => expect(save).toBeEnabled());
    fireEvent.click(save);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(ipc.settings).toHaveBeenCalledWith({
      ...defaults,
      shortcut: "Command+Shift+J",
    });
    expect(ipc.action).toHaveBeenCalledWith("end_recording");
  }
);

screenshotTest(
  "未获辅助功能权限时可点选修饰键，再按一次主键，不主动请求权限",
  async () => {
    ipc.record.mockResolvedValue({ status: "ok", data: false });
    const dialog = await editShortcut();
    expect(await dialog.findByText(/请勿同时按下/)).toBeVisible();
    fireEvent.click(dialog.getByRole("button", { name: "Command" }));
    fireEvent.click(dialog.getByRole("button", { name: "Shift" }));
    press("KeyA");
    expect(ipc.shortcut).toHaveBeenCalledWith("Command+Shift+A");
    expect(ipc.action).not.toHaveBeenCalledWith("recording_permission");
    await dialog.findByText("未检测到冲突");
    const enable = dialog.getByRole("button", { name: "开启组合键录入" });
    act(() => enable.focus());
    fireEvent.click(enable);
    expect(ipc.action).toHaveBeenCalledWith("recording_permission");
    fireEvent.blur(window);
    ipc.record.mockResolvedValue({ status: "ok", data: true });
    fireEvent.focus(window);
    expect(await dialog.findByText(/按下新的组合键/)).toBeVisible();
    expect(dialog.getByRole("textbox")).toHaveFocus();
  }
);

screenshotTest(
  "录入框失焦时不再提示直接按组合键，重新聚焦后仍可逐键录入",
  async () => {
    const dialog = await editShortcut();
    const field = dialog.getByRole("textbox");
    await dialog.findByText(/按下新的组合键/);
    act(() => field.blur());
    expect(dialog.queryByText(/按下新的组合键/)).toBeNull();
    expect(ipc.action).toHaveBeenCalledWith("end_recording");
    act(() => field.focus());
    await dialog.findByText(/按下新的组合键/);
    for (const key of ["Meta", "Shift"]) {
      press(key + "Left", { key });
      fireEvent.keyUp(field, { key, code: key + "Left" });
    }
    press("Space");
    expect(ipc.shortcut).toHaveBeenCalledWith("Command+Shift+Space");
  }
);

screenshotTest("切换窗口时释放保护，回来重新启用，旧录入通道失效", async () => {
  const dialog = await editShortcut();
  const field = dialog.getByRole("textbox", { name: "录入快捷键" });
  const channel = ipc.record.mock.calls[0][0];
  fireEvent.blur(window);
  expect(ipc.action).toHaveBeenCalledWith("end_recording");
  fireEvent.focus(window);
  await waitFor(() => expect(ipc.record).toHaveBeenCalledTimes(2));
  act(() => channel.onmessage("Command+Shift+A"));
  expect(field).toHaveValue("");
  expect(ipc.shortcut).not.toHaveBeenCalled();
  fireEvent.keyDown(field, { key: "Escape" });
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(ipc.action).toHaveBeenLastCalledWith("end_recording");
});

screenshotTest(
  "系统保留或应用仅有匹配配置时，标明来源且不显示解绑",
  async () => {
    const dialog = await editShortcut();
    ipc.shortcut.mockResolvedValueOnce({
      status: "ok",
      data: { owner: "macOS", evidence: "system" },
    });
    press("Digit4", { metaKey: true, shiftKey: true });
    expect(await dialog.findByRole("alert")).toHaveTextContent("macOS");
    expect(dialog.getByRole("button", { name: "保存" })).toBeDisabled();
    expect(dialog.queryByRole("button", { name: /解绑|停用/ })).toBeNull();
    ipc.shortcut.mockResolvedValueOnce({
      status: "ok",
      data: { owner: "Notes", evidence: "configured" },
    });
    press("F3", { altKey: true });
    expect(await dialog.findByRole("alert")).toHaveTextContent(/Notes.*配置/);
    expect(dialog.queryByRole("button", { name: /解绑|停用/ })).toBeNull();
    fireEvent.focus(window);
    await waitFor(() =>
      expect(dialog.getByRole("button", { name: "保存" })).toBeEnabled()
    );
    expect(ipc.settings).toHaveBeenCalledTimes(1);
  }
);

screenshotTest(
  "冲突时一次保存只接管当前组合，不停用其他应用的快捷键",
  async () => {
    ipc.settings.mockResolvedValueOnce({
      status: "ok",
      data: { settings: { ...defaults, enabled: true }, platform: "macos" },
    });
    const dialog = await editShortcut();
    ipc.shortcut.mockResolvedValueOnce({ status: "ok", data: configured });
    press("KeyA", { metaKey: true, shiftKey: true });
    expect(await dialog.findByRole("alert")).toHaveTextContent(
      /Example Capture.*接管/
    );
    expect(dialog.queryByRole("button", { name: /停用|解绑/ })).toBeNull();
    const save = dialog.getByRole("button", { name: "保存" });
    expect(save).toBeEnabled();
    fireEvent.click(save);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(ipc.settings).toHaveBeenCalledWith({
      ...defaults,
      enabled: true,
      shortcut: "Command+Shift+A",
      takeover: true,
    });
    expect(ipc.shortcut).toHaveBeenCalledTimes(1);
    expect(ipc.action).not.toHaveBeenCalledWith("disable_hotkeys");
  }
);
screenshotTest("接管失败时保留旧快捷键和弹窗，可直接改用空闲组合", async () => {
  const dialog = await editShortcut();
  ipc.shortcut.mockResolvedValueOnce({ status: "ok", data: configured });
  press("KeyA", { metaKey: true, shiftKey: true });
  await dialog.findByRole("alert");
  ipc.settings.mockResolvedValueOnce({
    status: "error",
    error: { message: "需要辅助功能权限" },
  });
  const save = dialog.getByRole("button", { name: "保存" });
  fireEvent.click(save);
  await waitFor(() =>
    expect(dialog.getByRole("alert")).toHaveTextContent("需要辅助功能权限")
  );
  expect(screen.getByText("⌃⌘A")).toBeVisible();
  press("KeyJ", { metaKey: true, shiftKey: true });
  await waitFor(() => expect(save).toBeEnabled());
  fireEvent.click(save);
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(ipc.settings).toHaveBeenLastCalledWith({
    ...defaults,
    shortcut: "Command+Shift+J",
    takeover: false,
  });
});

screenshotTest("截图未启用时，已保存的组合键也可能被其他应用占用", async () => {
  ipc.shortcut.mockResolvedValueOnce({ status: "ok", data: configured });
  const dialog = await editShortcut();
  press("KeyA", { ctrlKey: true, metaKey: true });
  expect(await dialog.findByRole("alert")).toHaveTextContent("Example Capture");
  expect(dialog.getByRole("button", { name: "保存" })).toBeEnabled();
  expect(ipc.shortcut).toHaveBeenCalledWith(defaults.shortcut);
});

screenshotTest("换个组合保留主键，跳过被占用的候选", async () => {
  ipc.shortcut.mockResolvedValueOnce(unknown).mockResolvedValueOnce(unknown);
  const dialog = await editShortcut();
  press("Space", { metaKey: true });
  fireEvent.click(await dialog.findByRole("button", { name: "换个组合" }));
  await waitFor(() =>
    expect(dialog.getByRole("button", { name: "保存" })).toBeEnabled()
  );
  expect(dialog.getByDisplayValue("⌘⌥空格")).toBeVisible();
  expect(ipc.shortcut).toHaveBeenLastCalledWith("Command+Alt+Space");
  expect(ipc.settings).toHaveBeenCalledTimes(1);
});

screenshotTest("候选组合全部冲突时保留输入值", async () => {
  ipc.shortcut.mockResolvedValue(unknown);
  const dialog = await editShortcut();
  const field = press("Space", { metaKey: true });
  fireEvent.click(await dialog.findByRole("button", { name: "换个组合" }));
  expect(await dialog.findByRole("alert")).toHaveTextContent(
    "没有找到可用组合"
  );
  expect(field).toHaveValue("⌘空格");
  expect(dialog.getByRole("button", { name: "保存" })).toBeDisabled();
});

screenshotTest("旧检查结果不能覆盖新冲突，Esc 放弃更改", async () => {
  const dialog = await editShortcut();
  let resolve!: (value: unknown) => void;
  const pending = new Promise((finish) => {
    resolve = finish;
  });
  ipc.shortcut.mockReturnValueOnce(pending).mockResolvedValueOnce({
    status: "error",
    error: { message: "已被占用" },
  });
  const key = press("KeyS", { ctrlKey: true });
  await waitFor(() => expect(ipc.shortcut).toHaveBeenCalledTimes(1));
  expect(dialog.getByRole("button", { name: "保存" })).toBeDisabled();
  press("F2", { ctrlKey: true });
  await dialog.findByRole("alert");
  await act(async () => resolve({ status: "ok", data: null }));
  expect(dialog.getByRole("alert")).toHaveTextContent("已被占用");
  expect(dialog.getByRole("button", { name: "保存" })).toBeDisabled();
  fireEvent.keyDown(key, { key: "Escape" });
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(ipc.settings).toHaveBeenCalledTimes(1);
});

screenshotTest(
  "检查后注册仍可能失败，保留原快捷键并在弹窗显示原因",
  async () => {
    const dialog = await editShortcut();
    press("KeyS", { metaKey: true });
    const save = dialog.getByRole("button", { name: "保存" });
    await waitFor(() => expect(save).toBeEnabled());
    ipc.settings.mockResolvedValueOnce({
      status: "error",
      error: { message: "快捷键已被占用" },
    });
    fireEvent.click(save);
    expect(await dialog.findByRole("alert")).toHaveTextContent(
      "快捷键已被占用"
    );
    expect(screen.getByText("⌃⌘A")).toBeVisible();
  }
);

screenshotTest("Windows 提供 PNG 和 JPEG，不显示 macOS 权限入口", async () => {
  ipc.settings.mockResolvedValueOnce({
    status: "ok",
    data: {
      settings: { ...defaults, shortcut: "Control+Alt+A" },
      platform: "windows",
      authorized: null,
      error: null,
    },
  });
  open();
  expect(await screen.findByText("Ctrl+Alt+A")).toBeVisible();
  expect(screen.queryByText("屏幕录制权限")).toBeNull();
  expect(screen.getByText("JPEG")).toBeVisible();
});
screenshotTest("Wayland 没有全局快捷键支持时仍可用托盘和系统选区", async () => {
  ipc.settings.mockResolvedValueOnce({
    status: "ok",
    data: {
      settings: { ...defaults, enabled: true },
      platform: "linux",
      authorized: null,
      error: null,
      shortcut_supported: false,
    },
  });
  open();
  expect(await screen.findByRole("button", { name: "立即截图" })).toBeEnabled();
  expect(screen.queryByRole("button", { name: "更改快捷键" })).toBeNull();
  expect(screen.queryByRole("switch", { name: "显示放大镜" })).toBeNull();
});

screenshotTest("Windows 原生录入支持空格和方向键，Esc 放弃", async () => {
  ipc.settings.mockResolvedValueOnce({
    status: "ok",
    data: {
      settings: { ...defaults, shortcut: "Control+Alt+A" },
      platform: "windows",
    },
  });
  ipc.shortcut.mockResolvedValueOnce({
    status: "ok",
    data: { owner: "Example App", evidence: "configured" },
  });
  const dialog = await editShortcut();
  const field = dialog.getByRole("textbox", { name: "录入快捷键" });
  act(() => ipc.record.mock.calls[0][0].onmessage("Control+Alt+Space"));
  expect(await dialog.findByRole("alert")).toHaveTextContent("Example App");
  expect(dialog.getByDisplayValue("Ctrl+Alt+空格")).toBeVisible();
  expect(dialog.getByRole("button", { name: "保存" })).toBeEnabled();
  expect(ipc.shortcut).toHaveBeenCalledWith("Control+Alt+Space");
  press("ArrowUp", { metaKey: true });
  await waitFor(() =>
    expect(dialog.getByRole("button", { name: "保存" })).toBeEnabled()
  );
  expect(dialog.getByDisplayValue("Win+↑")).toBeVisible();
  fireEvent.keyDown(field, { key: "Escape" });
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(ipc.settings).toHaveBeenCalledTimes(1);
});

screenshotTest(
  "允许符号、数字键盘和空格，未完成或重复输入不能保存",
  async () => {
    const dialog = await editShortcut();
    const save = dialog.getByRole("button", { name: "保存" });
    press("Space");
    press("Space", { shiftKey: true });
    press("KeyA", { metaKey: true, repeat: true });
    expect(save).toBeDisabled();
    expect(ipc.shortcut).not.toHaveBeenCalled();
    for (const [code, keys, shortcut] of [
      ["Comma", { altKey: true }, "Alt+Comma"],
      ["NumpadEnter", { ctrlKey: true }, "Control+NumpadEnter"],
      ["Space", { metaKey: true, shiftKey: true }, "Command+Shift+Space"],
    ] as const) {
      press(code, keys);
      await waitFor(() => expect(save).toBeEnabled());
      expect(ipc.shortcut).toHaveBeenLastCalledWith(shortcut);
    }
    fireEvent.click(save);
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByText("⌘⇧空格")).toBeVisible();
  }
);

screenshotTest("保存目录是另存为对话框的默认位置", async () => {
  open();
  expect(await screen.findByText("默认保存位置")).toBeVisible();
});
