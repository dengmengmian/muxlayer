import { fireEvent, screen, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { renderPage } from "@/components/test-utils";
import { SettingsHome } from "../SettingsHome";

const ipc = vi.hoisted(() => ({ settings: vi.fn(), action: vi.fn() }));
vi.mock("@/lib/bindings", async (original) => {
  const bindings = await original<typeof import("@/lib/bindings")>();
  return {
    ...bindings,
    commands: {
      ...bindings.commands,
      screenshotSettings: ipc.settings,
      screenshotAction: ipc.action,
    },
  };
});
const defaults = {
  enabled: false,
  shortcut: "Control+Command+A",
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
screenshotTest("快捷键注册失败时保留原快捷键并显示原因", async () => {
  open();
  const change = await screen.findByRole("button", { name: "更改快捷键" });
  ipc.settings.mockResolvedValueOnce({
    status: "error",
    error: { message: "快捷键已被占用" },
  });
  fireEvent.click(change);
  fireEvent.keyDown(change, {
    key: "s",
    code: "KeyS",
    metaKey: true,
    shiftKey: true,
  });
  expect(await screen.findByText(/快捷键已被占用/)).toBeVisible();
  expect(screen.getByText("⌃⌘A")).toBeVisible();
});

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

screenshotTest("系统截走组合键时给出提示，Esc 退出录制且不保存", async () => {
  open();
  const edit = await screen.findByRole("button", { name: "更改快捷键" });
  fireEvent.click(edit);
  expect(screen.getByText(/其他应用或系统/)).toBeVisible();
  fireEvent.keyDown(edit, { key: "Escape" });
  expect(screen.queryByText(/其他应用或系统/)).toBeNull();
  expect(ipc.settings).not.toHaveBeenCalledWith(
    expect.objectContaining({ shortcut: expect.any(String) })
  );
});

screenshotTest("macOS 提示可能同时触发其他应用的共享快捷键", async () => {
  open();
  expect(await screen.findByText(/同时唤起其他应用/)).toBeVisible();
});

screenshotTest("保存目录是另存为对话框的默认位置", async () => {
  open();
  expect(await screen.findByText("默认保存位置")).toBeVisible();
});
