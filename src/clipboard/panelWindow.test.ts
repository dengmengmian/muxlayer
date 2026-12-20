import { beforeEach, expect, it, vi } from "vitest";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { commands } from "@/lib/bindings";
import { panelWindow } from "./panelWindow";

const host = vi.hoisted(() => ({
  hide: vi.fn(),
  isVisible: vi.fn(async () => false),
  isFocused: vi.fn(async () => false),
  onFocusChanged: vi.fn(),
}));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => host }));
vi.mock("@/lib/bindings", () => ({
  commands: {
    clipboardPanelState: vi.fn(async () => ({
      status: "ok",
      data: { visible: true, focused: false },
    })),
    clipboardHidePanel: vi.fn(async () => ({ status: "ok" })),
  },
}));

beforeEach(() => {
  vi.clearAllMocks();
});

it("reads visibility and hides the Mac panel independently of its hidden WebView host", async () => {
  const win = panelWindow("MacIntel");
  expect(await win.isVisible()).toBe(true);
  expect(await win.isFocused()).toBe(false);
  await win.hide();
  expect(commands.clipboardHidePanel).toHaveBeenCalledOnce();
  expect(host.hide).not.toHaveBeenCalled();
});

it("keeps the regular Tauri window on Windows and Linux", () => {
  for (const platform of ["Win32", "Linux x86_64"])
    expect(panelWindow(platform)).toBe(getCurrentWindow());
});
