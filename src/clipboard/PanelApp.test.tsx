import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { PanelApp } from "./PanelApp";

const ipc = vi.hoisted(() => ({
  previewCleanup: vi.fn(),
  confirmCleanup: vi.fn(),
  icons: vi.fn(),
  patch: vi.fn(),
  mutate: vi.fn(),
  perform: vi.fn(),
  query: vi.fn(),
  settings: vi.fn(),
  status: vi.fn(),
  geometry: vi.fn(),
  visible: vi.fn(),
  focused: vi.fn(),
  hide: vi.fn(),
  layout: vi.fn(),
  readPrefs: vi.fn(),
  changed: () => {},
  focus: (_ev: { payload: boolean }) => {},
}));
vi.mock("@/lib/theme", () => ({ applyStoredTheme: vi.fn() }));
vi.mock("@/lib/bindings", () => ({
  events: {
    clipboardHistoryChanged: {
      listen: async (fn: () => void) => {
        ipc.changed = fn;
        return () => {};
      },
    },
    clipboardPreferencesChanged: { listen: async () => () => {} },
  },
}));
vi.mock("@tauri-apps/api/window", () => ({
  getCurrentWindow: () => ({
    isFocused: ipc.focused,
    isVisible: ipc.visible,
    hide: ipc.hide,
    onFocusChanged: async (fn: typeof ipc.focus) => {
      ipc.focus = fn;
      return () => {};
    },
  }),
}));
vi.mock("./api", () => ({
  previewClipboardCleanup: ipc.previewCleanup,
  confirmClipboardCleanup: ipc.confirmCleanup,
  fetchSourceIcons: ipc.icons,
  fetchHistoryPreview: async ({ id }: { id: string }) => ({
    id,
    kind: "plain_text",
    text: id,
    revision: 1,
  }),
  fetchClipboardGroups: async () => [{ id: "work", name: "工作" }],
  fetchClipboardSettings: ipc.readPrefs,
  fetchClipboardStatus: ipc.status,
  fetchPanelChrome: ipc.layout,
  fetchHistoryPage: ipc.query,
  applyClipboardSettings: ipc.patch,
  mutateClipboard: ipc.mutate,
  performClipboard: ipc.perform,
  openClipboardSettings: ipc.settings,
  syncPanelGeometry: ipc.geometry,
}));
const cards = ["first", "second"].map((id) => ({
  id,
  revision: 1,
  preview: id,
  meta_line: "",
  kind: "plain_text",
  // Keep the shared fixture from scheduling a delayed native icon lookup.
  source_app: "Editor.exe",
  copied_at: new Date().toISOString(),
}));
const page = {
  items: cards,
  revision: "1",
  total_estimate: 2,
  skipped_corrupt: 0,
  next_cursor: null,
};
beforeEach(async () => {
  vi.clearAllMocks();
  localStorage.removeItem("agentgate_clipboard_quick_cleanup_range");
  ipc.icons.mockResolvedValue({});
  ipc.visible.mockResolvedValue(true);
  ipc.focused.mockResolvedValue(true);
  ipc.geometry.mockResolvedValue(undefined);
  ipc.readPrefs.mockResolvedValue({
    panel_rows: 2,
    recording_enabled: true,
    collapse_after_paste: true,
  });
  ipc.layout.mockResolvedValue({
    columns: 8,
    row_height: 185,
    visible_rows: 2,
    panel_height: 474,
    max_height: 950,
    min_height: 265,
    panel_rows: 2,
  });
  ipc.status.mockResolvedValue({ paste_auto_available: true });
  ipc.query.mockResolvedValue(page);
  ipc.patch.mockImplementation(async (patch) => ({
    panel_rows: 2,
    recording_enabled: true,
    ...patch,
  }));
  ipc.mutate.mockResolvedValue({
    history_revision: "2",
    undo_token: "deleted",
  });
  ipc.perform.mockResolvedValue({ outcome: "dispatched" });
  render(<PanelApp />);
  await screen.findByText("first");
});
it("quick cleanup previews only old non-favorites and confirms the chosen cutoff", async () => {
  ipc.previewCleanup.mockImplementation(async (scope) => ({
    token: scope + "-token",
    affected_entries: scope === "older_than_1d" ? 1 : 2,
  }));
  ipc.confirmCleanup.mockResolvedValue({});
  expect(ipc.previewCleanup).not.toHaveBeenCalled();
  fireEvent.click(screen.getByRole("button", { name: "快速清理" }));
  expect(screen.getByRole("dialog", { name: "快速清理" })).toBeVisible();
  expect(screen.getByRole("radio", { name: "1 小时" })).toBeChecked();
  expect(ipc.previewCleanup).toHaveBeenCalledWith("older_than_1h", false);
  for (const [label, scope] of [
    ["3 小时", "older_than_3h"],
    ["6 小时", "older_than_6h"],
    ["1 天", "older_than_1d"],
  ]) {
    fireEvent.click(await screen.findByRole("radio", { name: label }));
    expect(ipc.previewCleanup).toHaveBeenLastCalledWith(scope, false);
  }
  expect(ipc.confirmCleanup).not.toHaveBeenCalled();
  ipc.query.mockResolvedValue({
    ...page,
    items: [cards[0]],
    total_estimate: 1,
  });
  fireEvent.click(await screen.findByRole("button", { name: "删除 1 条" }));
  expect(ipc.confirmCleanup).toHaveBeenCalledExactlyOnceWith(
    "older_than_1d-token"
  );
  expect(await screen.findByText("已删除 1 条记录")).toBeVisible();
  await waitFor(() => expect(screen.queryByText("second")).toBeNull());
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("remembers the last cleanup range after cancel and previews it again on reopen", async () => {
  ipc.previewCleanup.mockResolvedValue({ token: "old", affected_entries: 2 });
  fireEvent.click(screen.getByRole("button", { name: "快速清理" }));
  fireEvent.click(screen.getByRole("radio", { name: "6 小时" }));
  await screen.findByRole("button", { name: "删除 2 条" });
  fireEvent.click(screen.getByRole("button", { name: "取消" }));

  cleanup();
  render(<PanelApp />);
  await screen.findByText("first");
  ipc.previewCleanup.mockClear();
  ipc.previewCleanup.mockResolvedValue({ token: "new", affected_entries: 5 });
  fireEvent.click(screen.getByRole("button", { name: "快速清理" }));
  const selected = screen.getByRole("radio", { name: "6 小时" });
  expect(selected).toBeChecked();
  expect(selected).toHaveFocus();
  expect(ipc.previewCleanup).toHaveBeenCalledExactlyOnceWith(
    "older_than_6h",
    false
  );
  expect(
    await screen.findByRole("button", { name: "删除 5 条" })
  ).toBeEnabled();
  expect(ipc.confirmCleanup).not.toHaveBeenCalled();
});

it("never confirms a stale preview when switching cleanup ranges", async () => {
  let finish!: () => void;
  const slow = new Promise((resolve) => {
    finish = () => resolve({ token: "slow", affected_entries: 4 });
  });
  ipc.previewCleanup
    .mockResolvedValueOnce({ token: "first", affected_entries: 7 })
    .mockReturnValueOnce(slow)
    .mockResolvedValueOnce({ token: "last", affected_entries: 1 });
  fireEvent.click(screen.getByRole("button", { name: "快速清理" }));
  await screen.findByRole("button", { name: "删除 7 条" });
  fireEvent.click(screen.getByRole("radio", { name: "3 小时" }));
  expect(screen.getByRole("button", { name: "删除" })).toBeDisabled();
  fireEvent.click(screen.getByRole("radio", { name: "6 小时" }));
  await screen.findByRole("button", { name: "删除 1 条" });
  await act(async () => finish());
  fireEvent.click(screen.getByRole("button", { name: "删除 1 条" }));
  await screen.findByText("已删除 1 条记录");
  expect(ipc.confirmCleanup).toHaveBeenCalledExactlyOnceWith("last");
});

it("keeps panel shortcuts out of quick cleanup and cancels on Escape or blur", async () => {
  ipc.previewCleanup.mockResolvedValue({ token: "empty", affected_entries: 0 });
  const trigger = screen.getByRole("button", { name: "快速清理" });
  fireEvent.click(trigger);
  expect(await screen.findByText(/没有可清理的记录/)).toBeVisible();
  expect(screen.getByRole("button", { name: "删除" })).toBeDisabled();
  for (const key of ["Enter", "Delete", "Escape"])
    fireEvent.keyDown(window, { key });
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(ipc.perform).not.toHaveBeenCalled();
  expect(ipc.mutate).not.toHaveBeenCalled();
  expect(ipc.hide).not.toHaveBeenCalled();
  fireEvent.click(trigger);
  await act(async () => ipc.focus({ payload: false }));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(ipc.confirmCleanup).not.toHaveBeenCalled();
});

it("requires a fresh preview when quick cleanup fails", async () => {
  ipc.previewCleanup.mockResolvedValue({ token: "old", affected_entries: 2 });
  ipc.confirmCleanup.mockRejectedValueOnce({
    code: "clipboard_cleanup",
    message: "确认 token 无效",
  });
  fireEvent.click(screen.getByRole("button", { name: "快速清理" }));
  fireEvent.click(await screen.findByRole("button", { name: "删除 2 条" }));
  expect(await screen.findByText(/请重新预览/)).toBeVisible();
  ipc.previewCleanup.mockResolvedValueOnce({
    token: "new",
    affected_entries: 1,
  });
  fireEvent.click(screen.getByRole("button", { name: "重新预览" }));
  expect(
    await screen.findByRole("button", { name: "删除 1 条" })
  ).toBeEnabled();
  expect(ipc.confirmCleanup).toHaveBeenCalledTimes(1);
});

it("gives each source a stable header color across names and card order", async () => {
  const sources = [
    "Chrome",
    "MuxLayer",
    "chrome.app",
    "MuxLayer.exe",
    "编辑器",
    "编辑器",
  ];
  const items = sources.map((source_app, i) => ({
    ...cards[0],
    id: String(i),
    preview: "color " + i,
    source_app,
  }));
  const colors = () =>
    Array.from(
      document.querySelectorAll<HTMLElement>(".clipboard-card-header"),
      (header) => header.style.backgroundColor
    );
  ipc.query.mockResolvedValue({ ...page, items, total_estimate: items.length });
  await act(async () => ipc.changed());
  await screen.findByText("color 0");
  const initial = colors();
  expect(initial.every(Boolean)).toBe(true);
  expect(initial[0]).toBe(initial[2]);
  expect(initial[1]).toBe(initial[3]);
  expect(initial[4]).toBe(initial[5]);
  expect(new Set(initial).size).toBe(3);
  ipc.query.mockResolvedValue({
    ...page,
    items: [...items].reverse(),
    total_estimate: items.length,
  });
  await act(async () => ipc.changed());
  await waitFor(() => expect(colors()).toEqual([...initial].reverse()));
});

it("loads a visible application's icon once, sharing it across cards and preview", async () => {
  const icon = "data:image/png;base64,AAAA";
  ipc.icons.mockResolvedValue({ ChatGPT: icon });
  const items = Array.from({ length: 20 }, (_, index) => ({
    ...cards[0],
    id: String(index),
    preview: "sample " + index,
    source_app: index >= 16 ? "Offscreen" : index < 2 ? "ChatGPT" : "Safari",
  }));
  ipc.query.mockResolvedValue({ ...page, items, total_estimate: items.length });
  await act(async () => ipc.changed());
  const first = (await screen.findByText("sample 0")).closest("article")!;
  expect(first.querySelector(".clipboard-app-avatar")?.textContent).toBe("");
  expect(first.querySelector("img.clipboard-app-avatar")).toBeVisible();
  const rendered = () => document.querySelectorAll(`img[src="${icon}"]`).length;
  await waitFor(() => expect(rendered()).toBe(2));
  expect(ipc.icons).toHaveBeenCalledWith(["ChatGPT"]);
  fireEvent.keyDown(window, { key: " " });
  await waitFor(() => expect(rendered()).toBe(3));
  expect(ipc.icons).toHaveBeenCalledTimes(1);
});

it("uses bundled icons for Windows executable names without a native lookup", async () => {
  const items = cards.map((c, i) => ({
    ...c,
    source_app: i === 0 ? "ChatGPT.exe" : "Code.exe",
  }));
  ipc.query.mockResolvedValue({ ...page, items });
  await act(async () => ipc.changed());
  await screen.findByText("ChatGPT.exe");
  expect(document.querySelectorAll("img.clipboard-app-avatar")).toHaveLength(2);
  expect(ipc.icons).not.toHaveBeenCalled();
});

it("keeps source names and icons hidden in preview when disabled", async () => {
  cleanup();
  ipc.readPrefs.mockResolvedValue({
    recording_enabled: true,
    show_source: false,
  });
  render(<PanelApp />);
  await screen.findByText("first");
  fireEvent.keyDown(window, { key: " " });
  await screen.findByRole("dialog", { name: "内容预览" });
  expect(screen.queryByText("Editor.exe")).toBeNull();
  expect(document.querySelector(".clipboard-app-avatar")).toBeNull();
});

it("reports skipped corrupt previews", async () => {
  ipc.query.mockResolvedValue({ ...page, skipped_corrupt: 1 });
  await act(async () => ipc.changed());
  expect(await screen.findByText(/预览损坏.*已跳过/)).toBeVisible();
});
it("keeps editing and IME keys inside search", () => {
  const input = screen.getByLabelText("搜索");
  input.focus();
  for (const key of ["Delete", "Backspace", "ArrowRight"])
    expect(fireEvent.keyDown(input, { key })).toBe(true);
  fireEvent.keyDown(input, { key: "Enter", isComposing: true });
  expect(ipc.mutate).not.toHaveBeenCalled();
  expect(ipc.perform).not.toHaveBeenCalled();
});
it("leaves search on Escape, keeps the results navigable and clears on the next Escape", async () => {
  const input = screen.getByLabelText("搜索");
  input.focus();
  fireEvent.change(input, { target: { value: "Editor" } });
  const first = (await screen.findByText("first")).closest("article");
  fireEvent.keyDown(input, { key: "Escape", isComposing: true });
  expect(input).toHaveFocus();
  fireEvent.keyDown(input, { key: "Escape" });
  expect(input).toHaveValue("Editor");
  expect(first).toHaveFocus();
  fireEvent.keyDown(document.activeElement!, { key: "Escape", repeat: true });
  expect(input).toHaveValue("Editor");
  fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
  expect(screen.getByText("second").closest("article")).toHaveFocus();
  fireEvent.keyDown(document.activeElement!, { key: "Escape" });
  expect(input).toHaveValue("");
  expect(ipc.hide).not.toHaveBeenCalled();
  await screen.findByText("first");
  fireEvent.keyDown(document.activeElement!, { key: "Escape" });
  expect(ipc.hide).toHaveBeenCalledTimes(1);
});
it("leaves empty search without hiding the panel", () => {
  const input = screen.getByLabelText("搜索");
  input.focus();
  fireEvent.keyDown(input, { key: "Escape" });
  expect(screen.getByText("first").closest("article")).toHaveFocus();
  expect(ipc.hide).not.toHaveBeenCalled();
});
it("releases search even before results arrive", async () => {
  const input = screen.getByLabelText("搜索");
  input.focus();
  fireEvent.change(input, { target: { value: "Editor" } });
  fireEvent.keyDown(input, { key: "Escape" });
  expect(input).not.toHaveFocus();
  expect(input).toHaveValue("Editor");
  await screen.findByText("first");
  fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
  expect(screen.getByText("second").closest("article")).toHaveFocus();
});
it("handles the first arrow as soon as search results are mounted", async () => {
  const input = screen.getByLabelText("搜索");
  input.focus();
  fireEvent.change(input, { target: { value: "Editor" } });
  const observer = new MutationObserver(() => {
    if (!screen.queryByText("first")) return;
    observer.disconnect();
    fireEvent.keyDown(input, { key: "Escape" });
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
  });
  observer.observe(document.body, { childList: true, subtree: true });
  try {
    await waitFor(() =>
      expect(screen.getByText("second").closest("article")).toHaveFocus()
    );
  } finally {
    observer.disconnect();
  }
});
it("does not restore search focus when the panel is reopened", async () => {
  const input = screen.getByLabelText("搜索");
  input.focus();
  fireEvent.change(input, { target: { value: "Editor" } });
  await screen.findByText("first");
  await act(async () => ipc.focus({ payload: false }));
  await act(async () => ipc.focus({ payload: true }));
  await screen.findByText("first");
  expect(input).not.toHaveFocus();
  fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
  expect(screen.getByText("second").closest("article")).toHaveFocus();
});
it("creates groups in place", async () => {
  fireEvent.click(screen.getByLabelText("新建分组"));
  expect(ipc.settings).not.toHaveBeenCalled();
  const field = screen.getByLabelText("分组名称");
  fireEvent.change(field, { target: { value: "资料" } });
  fireEvent.submit(field.closest("form")!);
  await waitFor(() =>
    expect(ipc.mutate.mock.calls[0]?.[0]).toEqual({
      op: "create_group",
      name: "资料",
    })
  );
});
it("adds only the right-clicked card", async () => {
  fireEvent.contextMenu(screen.getByText("second"));
  expect(screen.queryByRole("menuitem", { name: "工作" })).toBeNull();
  fireEvent.click(screen.getByRole("menuitem", { name: "移至分组" }));
  fireEvent.click(screen.getByRole("menuitem", { name: "工作" }));
  await waitFor(() =>
    expect(ipc.mutate.mock.calls[0]?.[0]).toEqual({
      op: "add_to_group",
      group_id: "work",
      entry_ids: ["second"],
    })
  );
});
it("adjusts height by one row with the keyboard and retains the filter", async () => {
  expect(screen.queryByLabelText("可见排数")).toBeNull();
  fireEvent.keyDown(screen.getByRole("separator", { name: "面板高度" }), {
    key: "ArrowUp",
  });
  await waitFor(() =>
    expect(ipc.patch).toHaveBeenCalledWith(
      expect.objectContaining({ panel_height: 683 })
    )
  );
  expect(ipc.perform).not.toHaveBeenCalled();
  fireEvent.click(screen.getByLabelText("按类型筛选"));
  fireEvent.click(screen.getByRole("menuitemradio", { name: "图片" }));
  await waitFor(() =>
    expect(ipc.query).toHaveBeenLastCalledWith(
      expect.objectContaining({ kind_filter: "image" })
    )
  );
});
it("pauses without closing history", async () => {
  fireEvent.click(screen.getByLabelText("暂停记录"));
  await screen.findByLabelText("恢复记录");
  expect(ipc.patch).toHaveBeenCalledWith({ pause_until: "manual" });
  expect(screen.getByText("first")).toBeVisible();
});
const freshPage = {
  ...page,
  items: [
    { ...cards[0], id: "fresh", preview: "fresh", kind: "rich_text" },
    ...cards,
  ],
  total_estimate: 3,
  revision: "2",
};

it.each(["before", "after"])(
  "Shift+Enter targets the newest copy when it arrives %s the wake query",
  async (when) => {
    fireEvent.click(screen.getByText("second"));
    await act(async () => ipc.focus({ payload: false }));
    if (when === "before") ipc.query.mockResolvedValue(freshPage);
    await act(async () => ipc.focus({ payload: true }));
    if (when === "after") {
      ipc.query.mockResolvedValue(freshPage);
      await act(async () => ipc.changed());
    }
    expect(screen.getByText("fresh").closest("article")).toHaveAttribute(
      "aria-current",
      "true"
    );
    fireEvent.keyDown(window, { key: "Enter", shiftKey: true });
    expect(ipc.perform).toHaveBeenCalledExactlyOnceWith(
      expect.objectContaining({ action: "paste_plain", entry_ids: ["fresh"] })
    );
  }
);

it("accepts one early Shift+Enter without pasting the parked card", async () => {
  await act(async () => ipc.focus({ payload: false }));
  let finish!: (value: typeof freshPage) => void;
  ipc.query.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    })
  );
  await act(async () => ipc.focus({ payload: true }));
  fireEvent.keyDown(window, { key: "Enter", shiftKey: true });
  fireEvent.keyDown(window, { key: "Enter", shiftKey: true, repeat: true });
  expect(ipc.perform).not.toHaveBeenCalled();
  await act(async () => finish(freshPage));
  expect(ipc.perform).toHaveBeenCalledExactlyOnceWith(
    expect.objectContaining({ action: "paste_plain", entry_ids: ["fresh"] })
  );
});

it("discards an early paste if the panel loses focus before the query finishes", async () => {
  await act(async () => ipc.focus({ payload: false }));
  let finish!: (value: typeof freshPage) => void;
  ipc.query.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    })
  );
  await act(async () => ipc.focus({ payload: true }));
  fireEvent.keyDown(window, { key: "Enter", shiftKey: true });
  await act(async () => ipc.focus({ payload: false }));
  await act(async () => finish(freshPage));
  await act(async () => ipc.focus({ payload: true }));
  expect(ipc.perform).not.toHaveBeenCalled();
});

it("respects a deliberate first-card selection when a new copy arrives", async () => {
  fireEvent.click(screen.getByText("first"));
  ipc.query.mockResolvedValue(freshPage);
  await act(async () => ipc.changed());
  fireEvent.keyDown(window, { key: "Enter", shiftKey: true });
  expect(ipc.perform).toHaveBeenCalledExactlyOnceWith(
    expect.objectContaining({ action: "paste_plain", entry_ids: ["first"] })
  );
});

it("keeps selection by id across new captures", async () => {
  fireEvent.click(screen.getByText("second"));
  ipc.query.mockResolvedValue({
    ...page,
    items: [{ ...cards[0], id: "new", preview: "new" }, ...cards],
  });
  await act(async () => ipc.changed());
  expect(screen.getByText("second").closest("article")).toHaveAttribute(
    "data-selected",
    "true"
  );
});
it("opens the image itself in preview, never a placeholder", async () => {
  const { PreviewContentBody } = await import("./cardUi");
  render(
    <PreviewContentBody
      kind="image"
      text="data:image/png;base64,QUJD"
      thumbRef="data:image/png;base64,REVG"
    />
  );
  expect(document.querySelector(".clipboard-preview-art")).toHaveAttribute(
    "src",
    "data:image/png;base64,QUJD"
  );
});
it("keeps multi-selection actions in the toolbar without a permanent footer", async () => {
  for (const label of ["first", "second"])
    fireEvent.click(screen.getByText(label), { metaKey: true });
  expect(document.querySelector(".clipboard-footer")).toBeNull();
  const add = screen.getByRole("button", { name: "所选加入分组" });
  expect(add.closest(".clipboard-toolbar")).not.toBeNull();
  fireEvent.click(add);
  fireEvent.click(screen.getByRole("menuitem", { name: "工作" }));
  expect(ipc.mutate.mock.calls[0]?.[0]).toEqual({
    op: "add_to_group",
    group_id: "work",
    entry_ids: ["first", "second"],
  });
});
it("starts a 150 ms slide immediately on both first and repeat opens", async () => {
  cleanup();
  const old = Element.prototype.animate;
  const options: KeyframeAnimationOptions[] = [];
  Element.prototype.animate = function (_frames, timing) {
    if (this.classList.contains("clipboard-root"))
      options.push(timing as KeyframeAnimationOptions);
    return {} as Animation;
  };
  try {
    render(<PanelApp />);
    await screen.findByText("first");
    await act(async () => ipc.focus({ payload: false }));
    await act(async () => ipc.focus({ payload: true }));
    expect(options.map(({ duration, delay = 0 }) => [duration, delay])).toEqual(
      [
        [150, 0],
        [150, 0],
      ]
    );
    expect(options[1]?.easing).toBe("cubic-bezier(0.25, 0.55, 0.32, 1)");
  } finally {
    Element.prototype.animate = old;
  }
});

it("does not slide twice on native cold launch and still animates a warm reopen", async () => {
  cleanup();
  const old = Element.prototype.animate;
  const slides: number[] = [];
  Element.prototype.animate = function (_frames, timing) {
    if (this.classList.contains("clipboard-root"))
      slides.push(Number((timing as KeyframeAnimationOptions).duration));
    return {} as Animation;
  };
  try {
    render(<PanelApp nativeSlide />);
    await screen.findByText("first");
    expect(slides).toEqual([]);
    await act(async () => ipc.focus({ payload: false }));
    await act(async () => ipc.focus({ payload: true }));
    expect(slides).toEqual([150]);
  } finally {
    Element.prototype.animate = old;
  }
});

it("animates cards once per opening without flashing the surface or fading on refresh", async () => {
  const panel = vi.fn();
  const card = vi.fn(() => ({ startTime: null, cancel: vi.fn() }));
  const surface = vi.fn(
    (_frames: Keyframe[], _opts: KeyframeAnimationOptions) => ({
      startTime: null,
      cancel: vi.fn(),
    })
  );
  Object.defineProperty(document.querySelector(".clipboard-root")!, "animate", {
    value: surface,
  });
  Object.defineProperty(
    document.querySelector(".clipboard-panel")!,
    "animate",
    { value: panel }
  );
  Object.defineProperty(screen.getAllByRole("article")[0]!, "animate", {
    value: card,
  });
  const reopen = async () => {
    await act(async () => ipc.focus({ payload: false }));
    await act(async () => ipc.focus({ payload: true }));
  };
  await reopen();
  await act(async () => ipc.focus({ payload: true }));
  await act(async () => ipc.changed());
  expect(panel).not.toHaveBeenCalled();
  expect(card).toHaveBeenCalledTimes(1);
  expect(card).toHaveBeenCalledWith(
    [expect.objectContaining({ boxShadow: "none" })],
    expect.objectContaining({ easing: "steps(2, end)" })
  );
  // The panel may still be hidden at focus. WebKit must start the animations on
  // its rendering timeline, without a timestamp backdated to the focus event.
  expect(surface.mock.results[0]!.value.startTime).toBeNull();
  expect(card.mock.results[0]!.value.startTime).toEqual(
    surface.mock.results[0]!.value.startTime
  );
  expect(surface).toHaveBeenCalledTimes(1);
  expect(surface.mock.calls[0]![1].duration).toBe(150);
  expect(surface.mock.calls[0]![0][0].transform).toContain("100%");
  for (const frame of surface.mock.calls[0]![0]) {
    expect(frame).not.toHaveProperty("opacity");
    expect(frame).not.toHaveProperty("boxShadow");
  }
  await reopen();
  expect(surface).toHaveBeenCalledTimes(2);
  vi.stubGlobal("matchMedia", () => ({ matches: true }));
  try {
    await reopen();
    expect(surface).toHaveBeenCalledTimes(2);
    expect(card).toHaveBeenCalledTimes(2);
  } finally {
    vi.unstubAllGlobals();
  }
});
it("does not ask native to resize on focus, history changes or filtering", async () => {
  ipc.geometry.mockClear();
  await act(async () => ipc.focus({ payload: false }));
  await act(async () => ipc.focus({ payload: true }));
  await act(async () => ipc.changed());
  await act(async () => {
    fireEvent.keyDown(window, { key: "2", metaKey: true });
  });
  expect(ipc.geometry).not.toHaveBeenCalled();
  fireEvent.keyDown(screen.getByRole("separator", { name: "面板高度" }), {
    key: "ArrowDown",
  });
  await waitFor(() => expect(ipc.geometry).toHaveBeenCalledTimes(1));
});
it("can open the current result menu from search and keeps keyboard focus on history refresh", async () => {
  const input = screen.getByLabelText("搜索");
  input.focus();
  fireEvent.keyDown(input, { key: "ArrowDown", metaKey: true });
  expect(screen.getByRole("menuitem", { name: "收藏" })).toHaveFocus();
  fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
  expect(screen.getByRole("menuitem", { name: "删除记录" })).toHaveFocus();
  ipc.query.mockResolvedValue({ ...page, items: cards.map((c) => ({ ...c })) });
  await act(async () => ipc.changed());
  expect(screen.getByRole("menuitem", { name: "删除记录" })).toHaveFocus();
  fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
  expect(screen.getByRole("menuitem", { name: "收藏" })).toHaveFocus();
});
it("can favorite a selection from the keyboard menu", async () => {
  fireEvent.click(screen.getByText("second"), { shiftKey: true });
  fireEvent.keyDown(window, { key: "ArrowDown", metaKey: true });
  fireEvent.click(screen.getByRole("menuitem", { name: "收藏" }));
  await waitFor(() =>
    expect(ipc.mutate.mock.calls[0]?.[0]).toEqual({
      op: "toggle_favorite",
      entry_ids: ["first", "second"],
    })
  );
});
it("offers plain text paste actions after removing the bottom row", async () => {
  fireEvent.contextMenu(screen.getByText("second"));
  fireEvent.click(screen.getByRole("menuitem", { name: "粘贴为纯文本" }));
  await waitFor(() =>
    expect(ipc.perform.mock.calls[0]?.[0]).toMatchObject({
      action: "paste_plain",
      entry_ids: ["second"],
    })
  );
});
it("uses a quiet permission link and ignores stale permission replies", async () => {
  let reply!: (value: { paste_auto_available: boolean }) => void;
  const pending = new Promise<{ paste_auto_available: boolean }>((resolve) => {
    reply = resolve;
  });
  ipc.status
    .mockResolvedValueOnce({
      paste_auto_available: false,
      paste_auto_hint: "当前版本没有权限",
    })
    .mockReturnValueOnce(pending);
  await act(async () => ipc.focus({ payload: false }));
  await act(async () => ipc.focus({ payload: true }));
  expect(screen.getByText("去授权")).toHaveClass("clipboard-a11y-link");
  expect(screen.getByText("去授权")).toHaveAttribute(
    "title",
    "当前版本没有权限"
  );
  await act(async () => ipc.focus({ payload: false }));
  await act(async () => ipc.focus({ payload: true }));
  await act(async () => ipc.focus({ payload: false }));
  await act(async () => ipc.focus({ payload: true }));
  await act(async () => reply({ paste_auto_available: false }));
  expect(screen.queryByText("去授权")).toBeNull();
});
it("leaves a button's own delete key alone", () => {
  const button = screen.getByLabelText("新建分组");
  button.focus();
  fireEvent.keyDown(button, { key: "Delete" });
  expect(ipc.mutate).not.toHaveBeenCalled();
});
it("returns directly to the current card when the type menu is dismissed outside", () => {
  fireEvent.click(screen.getByText("second"));
  const trigger = screen.getByLabelText("按类型筛选");
  trigger.focus();
  fireEvent.click(trigger);
  const menu = screen.getByRole("menu", { name: "按类型筛选" });
  fireEvent.mouseDown(menu.parentElement!);
  expect(trigger).not.toHaveFocus();
  expect(trigger).toHaveAttribute("aria-expanded", "false");
  expect(screen.getByText("second").closest("article")).toHaveFocus();
  fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
  expect(screen.getByText("first").closest("article")).toHaveFocus();
  expect(ipc.hide).not.toHaveBeenCalled();
});

it("keeps the applied type when navigating the menu and clicking outside", async () => {
  const trigger = screen.getByLabelText("按类型筛选");
  fireEvent.click(trigger);
  fireEvent.click(screen.getByRole("menuitemradio", { name: "图片" }));
  await waitFor(() =>
    expect(ipc.query).toHaveBeenLastCalledWith(
      expect.objectContaining({ kind_filter: "image" })
    )
  );
  expect(trigger).not.toHaveFocus();
  fireEvent.click(trigger);
  const checked = screen.getByRole("menuitemradio", { checked: true });
  expect(checked).toHaveFocus();
  fireEvent.keyDown(checked, { key: "ArrowUp" });
  expect(screen.getByRole("menuitemradio", { name: "颜色" })).toHaveFocus();
  fireEvent.mouseDown(screen.getByRole("menu").parentElement!);
  expect(trigger).toHaveTextContent("图片");
  fireEvent.keyDown(document.activeElement!, { key: "Escape" });
  expect(ipc.hide).toHaveBeenCalledTimes(1);
});

it("returns to history from a focused filter", () => {
  const filter = screen.getByLabelText("按类型筛选");
  fireEvent.click(filter);
  fireEvent.click(screen.getByRole("menuitemradio", { name: "代码" }));
  filter.focus();
  fireEvent.keyDown(filter, { key: "1", metaKey: true });
  expect(filter).toHaveTextContent("全部类型");
});
it("leaves the type filter on Escape without clearing it or hiding the panel", async () => {
  const filter = screen.getByLabelText("按类型筛选");
  fireEvent.click(filter);
  fireEvent.click(screen.getByRole("menuitemradio", { name: "代码" }));
  const first = (await screen.findByText("first")).closest("article");
  filter.focus();
  fireEvent.keyDown(filter, { key: "ArrowDown" });
  expect(screen.getByRole("menuitemradio", { name: "代码" })).toHaveFocus();
  fireEvent.keyDown(window, { key: "Escape" });
  expect(first).toHaveFocus();
  expect(filter).toHaveTextContent("代码");
  expect(ipc.hide).not.toHaveBeenCalled();
  fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
  expect(screen.getByText("second").closest("article")).toHaveFocus();
  fireEvent.keyDown(document.activeElement!, { key: "Escape" });
  expect(ipc.hide).toHaveBeenCalledTimes(1);
});
it("releases the filter even when only Escape keyup reaches the trigger", () => {
  fireEvent.click(screen.getByText("second"));
  const filter = screen.getByLabelText("按类型筛选");
  filter.focus();
  fireEvent.keyUp(filter, { key: "Escape" });
  expect(screen.getByText("second").closest("article")).toHaveFocus();
  expect(ipc.hide).not.toHaveBeenCalled();
});
it("leaves an empty type filter on Escape and does not refocus it on reopen", async () => {
  const filter = screen.getByLabelText("按类型筛选");
  ipc.query.mockResolvedValueOnce({ ...page, items: [], total_estimate: 0 });
  fireEvent.click(filter);
  fireEvent.click(screen.getByRole("menuitemradio", { name: "图片" }));
  await screen.findByText(/暂无记录/);
  fireEvent.click(filter);
  fireEvent.keyDown(document.activeElement!, { key: "Escape" });
  expect(filter).not.toHaveFocus();
  expect(filter).toHaveTextContent("图片");
  expect(ipc.hide).not.toHaveBeenCalled();
  filter.focus();
  await act(async () => ipc.focus({ payload: false }));
  await act(async () => ipc.focus({ payload: true }));
  await screen.findByText("first");
  expect(filter).not.toHaveFocus();
});
it("animates cards after reopening from an empty view", async () => {
  ipc.query.mockResolvedValueOnce({ ...page, items: [], total_estimate: 0 });
  fireEvent.click(screen.getByLabelText("按类型筛选"));
  fireEvent.click(screen.getByRole("menuitemradio", { name: "图片" }));
  await waitFor(() => expect(screen.queryAllByRole("article")).toHaveLength(0));
  const animated: string[] = [];
  const old = Element.prototype.animate;
  Element.prototype.animate = function () {
    animated.push(this.className);
    return {} as Animation;
  };
  try {
    await act(async () => ipc.focus({ payload: false }));
    await act(async () => ipc.focus({ payload: true }));
    await screen.findByText("second");
    expect(animated).toEqual([
      "clipboard-root",
      "clipboard-card",
      "clipboard-card",
    ]);
    await act(async () => ipc.changed());
    expect(animated).toEqual([
      "clipboard-root",
      "clipboard-card",
      "clipboard-card",
    ]);
  } finally {
    Element.prototype.animate = old;
  }
});
it("copies without dispatching paste and can focus search", async () => {
  fireEvent.keyDown(window, { key: "c", metaKey: true });
  expect(ipc.perform.mock.calls[0]?.[0].action).toBe("copy_only");
  fireEvent.keyDown(window, { key: "f", metaKey: true });
  expect(screen.getByLabelText("搜索")).toHaveFocus();
});
it("can edit a draft then paste without mutating history", async () => {
  fireEvent.keyDown(window, { key: "e", metaKey: true });
  const input = await screen.findByLabelText("编辑内容");
  fireEvent.change(input, { target: { value: "edited" } });
  fireEvent.keyDown(input, { key: "Enter", metaKey: true });
  expect(ipc.perform.mock.calls[0]?.[0].draft).toBe("edited");
  expect(ipc.mutate).not.toHaveBeenCalled();
});
it("uses shift to select a range", () => {
  fireEvent.click(screen.getByText("second"), { shiftKey: true });
  expect(screen.getByText("已选 2")).toBeVisible();
});

it("opens the clicked card's preview even when other cards were selected", async () => {
  fireEvent.click(screen.getByText("first"), { metaKey: true });
  fireEvent.click(screen.getByText("second"), { metaKey: true });
  fireEvent.click(screen.getAllByLabelText("更多操作")[1]!);
  fireEvent.click(screen.getByRole("menuitem", { name: "预览" }));
  const dialog = await screen.findByRole("dialog");
  expect(dialog).toHaveTextContent("second");
  expect(screen.queryByRole("menu")).toBeNull();
});

it("targets only the clicked item for favorite, delete and undo", async () => {
  fireEvent.contextMenu(screen.getByText("second"));
  fireEvent.click(screen.getByRole("menuitem", { name: "收藏" }));
  await waitFor(() =>
    expect(ipc.mutate.mock.calls[0]?.[0]).toEqual({
      op: "toggle_favorite",
      entry_ids: ["second"],
    })
  );
  fireEvent.contextMenu(screen.getByText("second"));
  fireEvent.click(screen.getByRole("menuitem", { name: "删除记录" }));
  await waitFor(() =>
    expect(ipc.mutate.mock.calls[1]?.[0]).toEqual({
      op: "delete_entries",
      entry_ids: ["second"],
    })
  );
  fireEvent.click(await screen.findByRole("button", { name: "撤销" }));
  expect(ipc.mutate.mock.calls[2]?.[0]).toEqual({ op: "undo_delete" });
});

function moveMouse(target: HTMLElement) {
  const event = new MouseEvent("mousemove", { bubbles: true });
  Object.defineProperty(event, "movementX", { value: 4 });
  fireEvent(target, event);
}

it("keeps keyboard menu focus when the trigger appears under a stationary pointer", () => {
  fireEvent.keyDown(window, { key: "ArrowDown", metaKey: true });
  const trigger = screen.getByRole("menuitem", { name: "移至分组" });
  const favorite = screen.getByRole("menuitem", { name: "收藏" });
  fireEvent.mouseOver(trigger);
  fireEvent.mouseMove(trigger);
  expect(trigger).toHaveAttribute("aria-expanded", "false");
  expect(favorite).toHaveFocus();
  moveMouse(trigger);
  expect(screen.getByRole("menuitem", { name: "工作" })).toHaveFocus();
  fireEvent.mouseOver(favorite);
  expect(trigger).toHaveAttribute("aria-expanded", "true");
  moveMouse(favorite);
  expect(trigger).toHaveAttribute("aria-expanded", "false");
});

it("shows the checked group and removes membership without deleting", async () => {
  ipc.query.mockResolvedValue({
    ...page,
    items: [cards[0], { ...cards[1], favorite: true, group_ids: ["work"] }],
  });
  await act(async () => ipc.changed());
  fireEvent.contextMenu(screen.getByText("second"));
  expect(screen.getByRole("menuitem", { name: "取消收藏" })).toBeVisible();
  moveMouse(screen.getByRole("menuitem", { name: "移至分组" }));
  expect(screen.getByRole("menuitem", { name: "工作" })).toHaveAttribute(
    "aria-current",
    "true"
  );
  fireEvent.click(screen.getByRole("menuitem", { name: "移出分组" }));
  expect(ipc.mutate.mock.calls[0]?.[0]).toEqual({
    op: "move_to_group",
    entry_id: "second",
    group_id: null,
  });
});

it("keeps adjacent rows mounted and never pages on a wheel tick", async () => {
  ipc.query.mockImplementation(async ({ limit, cursor }) => ({
    ...page,
    total_estimate: 600,
    items: Array.from({ length: limit }, (_, i) => ({
      ...cards[0],
      id: String(i + Number(cursor)),
      preview: "clip " + (i + Number(cursor)),
    })),
  }));
  await act(async () => ipc.changed());
  const rail = document.querySelector(".clipboard-grid-wrap")!;
  fireEvent.wheel(rail, { deltaY: 48 });
  expect(screen.getByText("clip 0")).toBeVisible();
  expect(screen.getByText("clip 16")).toBeVisible();
  expect(screen.queryByText("加载中…")).toBeNull();
  fireEvent.scroll(rail, { target: { scrollTop: 1970 } });
  await screen.findByText("clip 80");
  expect(screen.getAllByRole("article").length).toBeLessThanOrEqual(64);
  fireEvent.scroll(rail, { target: { scrollTop: 0 } });
  await screen.findByText("clip 0");
});

it("keeps keyboard actions on screen and prefetches before the last buffered row", async () => {
  ipc.query.mockImplementation(async ({ limit, cursor }) => ({
    ...page,
    total_estimate: 600,
    items: Array.from({ length: limit }, (_, i) => ({
      ...cards[0],
      id: String(i + Number(cursor)),
      preview: "clip " + (i + Number(cursor)),
    })),
  }));
  await act(async () => ipc.changed());
  const rail = document.querySelector(".clipboard-grid-wrap")!;
  fireEvent.scroll(rail, { target: { scrollTop: 209 } });
  expect(screen.getByText("clip 8").closest("article")).toHaveAttribute(
    "data-selected",
    "true"
  );
  fireEvent.scroll(rail, { target: { scrollTop: 1045 } });
  await waitFor(() =>
    expect(
      ipc.query.mock.calls[ipc.query.mock.calls.length - 1]?.[0].cursor
    ).toBe("24")
  );
  expect(screen.getByText("clip 40").closest("article")).toHaveAttribute(
    "data-selected",
    "true"
  );
  fireEvent.keyDown(window, { key: "Enter" });
  expect(ipc.perform.mock.calls[0]?.[0].entry_ids).toEqual(["40"]);
});

it("creates a selected, editable tab inline and cancels with Escape", () => {
  fireEvent.click(screen.getByLabelText("新建分组"));
  const field = screen.getByLabelText("分组名称") as HTMLInputElement;
  expect(field.closest(".clipboard-group-scroll")).toBeTruthy();
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(field).toHaveFocus();
  expect(field.value).toBe("未命名");
  expect(field.selectionStart).toBe(0);
  expect(field.selectionEnd).toBe(field.value.length);
  fireEvent.keyDown(field, { key: "Escape" });
  expect(screen.queryByLabelText("分组名称")).toBeNull();
  expect(ipc.mutate).not.toHaveBeenCalled();
});

it("submits inline names on blur and keeps IME Enter local", async () => {
  fireEvent.click(screen.getByLabelText("新建分组"));
  const input = screen.getByLabelText("分组名称");
  fireEvent.change(input, { target: { value: "项目" } });
  fireEvent.keyDown(input, { key: "Enter", isComposing: true });
  expect(ipc.mutate).not.toHaveBeenCalled();
  fireEvent.blur(input);
  await waitFor(() =>
    expect(ipc.mutate.mock.calls[0]?.[0]).toEqual({
      op: "create_group",
      name: "项目",
    })
  );
});
it("manages color, rename, and confirmed deletion on the group tab", async () => {
  const tab = screen.getByText("工作");
  fireEvent.contextMenu(tab);
  fireEvent.click(screen.getByLabelText("蓝色"));
  await waitFor(() =>
    expect(ipc.mutate.mock.calls[0]?.[0]).toEqual({
      op: "set_group_color",
      group_id: "work",
      color: 4,
    })
  );
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  fireEvent.contextMenu(tab);
  fireEvent.click(screen.getByText("重命名"));
  const input = screen.getByLabelText("分组名称");
  expect(input.closest(".clipboard-group-scroll")).toBeTruthy();
  fireEvent.keyDown(input, { key: "Escape" });
  fireEvent.contextMenu(screen.getByText("工作"));
  fireEvent.click(screen.getByRole("menuitem", { name: "删除分组" }));
  expect(screen.getByText("确认删除")).toBeVisible();
  expect(ipc.mutate).toHaveBeenCalledTimes(1);
});
it("moves keyboard focus from the clicked card with exactly one selection", () => {
  const [first, second] = screen.getAllByRole("article");
  first!.focus();
  fireEvent.click(first!);
  fireEvent.keyDown(first!, { key: "ArrowRight" });
  expect(second).toHaveFocus();
  expect(first).toHaveAttribute("data-selected", "false");
  expect(second).toHaveAttribute("data-selected", "true");
});
it.each(["shift", "command", "range"])(
  "collapses %s multiselect on a plain arrow and pastes only the destination",
  (mode) => {
    const [first, second] = screen.getAllByRole("article");
    if (mode === "command") {
      fireEvent.click(first!, { metaKey: true });
      fireEvent.click(second!, { metaKey: true });
    } else if (mode === "shift") fireEvent.click(second!, { shiftKey: true });
    else fireEvent.keyDown(window, { key: "ArrowRight", shiftKey: true });
    expect(screen.getByText("已选 2")).toBeVisible();
    fireEvent.keyDown(window, { key: "ArrowLeft" });
    expect(screen.queryByText("已选 2")).toBeNull();
    expect(first).toHaveAttribute("data-selected", "true");
    expect(second).toHaveAttribute("data-selected", "false");
    fireEvent.keyDown(window, { key: "Enter" });
    expect(ipc.perform.mock.calls[0]?.[0].entry_ids).toEqual(["first"]);
  }
);
it("cycles tabs with Command arrows and leaves editing shortcuts alone", async () => {
  for (const [key, expected] of [
    ["ArrowRight", "favorites"],
    ["ArrowRight", "group:work"],
    ["ArrowRight", "history"],
    ["ArrowLeft", "group:work"],
  ]) {
    fireEvent.keyDown(window, { key, metaKey: true });
    await waitFor(() =>
      expect(ipc.query).toHaveBeenLastCalledWith(
        expect.objectContaining({ group: expected })
      )
    );
  }
  const input = screen.getByLabelText("搜索");
  expect(fireEvent.keyDown(input, { key: "ArrowLeft", metaKey: true })).toBe(
    true
  );
});
it("opens the selected card's menu via Command Down and restores focus on Escape", () => {
  fireEvent.click(screen.getByText("second"));
  fireEvent.keyDown(window, { key: "ArrowDown", metaKey: true });
  expect(screen.getByRole("menuitem", { name: "收藏" })).toHaveFocus();
  fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
  expect(screen.getByRole("menuitem", { name: "粘贴为纯文本" })).toHaveFocus();
  fireEvent.keyDown(document.activeElement!, { key: "Escape" });
  expect(screen.queryByRole("menu")).toBeNull();
  expect(screen.getByText("second").closest("article")).toHaveFocus();
});

it("waits for the actual grid dimensions before rendering the first page", async () => {
  cleanup();
  ipc.query.mockClear();
  let reply!: (response: {
    columns: number;
    row_height: number;
    visible_rows: number;
  }) => void;
  ipc.layout.mockReturnValueOnce(
    new Promise((resolve) => {
      reply = resolve;
    })
  );
  await act(async () => {
    render(<PanelApp />);
  });
  expect(screen.queryAllByRole("article")).toHaveLength(0);
  expect(ipc.query).not.toHaveBeenCalled();
  await act(async () =>
    reply({ columns: 5, row_height: 192, visible_rows: 2 })
  );
  expect(await screen.findByText("first")).toBeVisible();
  expect(ipc.query).toHaveBeenCalledTimes(1);
  expect(ipc.query).toHaveBeenCalledWith(
    expect.objectContaining({ limit: 40 })
  );
});
it("prepares the default history position while hidden, not on the first visible frame", async () => {
  const grid = document.querySelector(".clipboard-grid-wrap")!;
  grid.scrollTop = 180;
  await act(async () => ipc.focus({ payload: false }));
  expect(grid.scrollTop).toBe(0);
  await act(async () => ipc.focus({ payload: true }));
  expect(grid.scrollTop).toBe(0);
});
it.each(["pinned_panel", "remember_last_group"])(
  "keeps the current position on refocus with %s",
  async (pref) => {
    cleanup();
    ipc.readPrefs.mockResolvedValueOnce({
      panel_rows: 2,
      recording_enabled: true,
      [pref]: true,
    });
    render(<PanelApp />);
    await screen.findByText("first");
    const grid = document.querySelector(".clipboard-grid-wrap")!;
    grid.scrollTop = 180;
    await act(async () => ipc.focus({ payload: false }));
    await act(async () => ipc.focus({ payload: true }));
    expect(grid.scrollTop).toBe(180);
  }
);
it("advertises the Command menu shortcut and leaves Option arrows unbound", async () => {
  for (const key of ["ArrowDown", "ArrowLeft", "ArrowRight"])
    expect(fireEvent.keyDown(window, { key, altKey: true })).toBe(true);
  expect(screen.queryByRole("menu")).toBeNull();
  const trigger = screen.getAllByLabelText("更多操作")[0]!;
  expect(trigger.getAttribute("title")).toContain("⌘↓");
  expect(trigger).toHaveAttribute("aria-keyshortcuts", "Meta+ArrowDown");
  expect(trigger.title).not.toContain("F10");
  fireEvent.keyDown(window, { key: "ArrowDown", metaKey: true });
  expect(screen.getByRole("menu")).toBeVisible();
});
it("retries an unavailable initial layout on reopen without looping", async () => {
  cleanup();
  ipc.layout.mockClear().mockRejectedValueOnce(new Error("面板尺寸获取失败"));
  ipc.query.mockClear();
  render(<PanelApp />);
  await screen.findByText("面板尺寸获取失败");
  expect(ipc.layout).toHaveBeenCalledTimes(1);
  expect(ipc.query).not.toHaveBeenCalled();
  await act(async () => ipc.focus({ payload: false }));
  await act(async () => ipc.focus({ payload: true }));
  expect(ipc.layout).toHaveBeenCalledTimes(2);
  expect(await screen.findByText("first")).toBeVisible();
});

it("navigates the menu even when the WebView sends the key to the window and executes Enter once", async () => {
  fireEvent.click(screen.getByText("second"));
  fireEvent.keyDown(window, { key: "ArrowDown", metaKey: true });
  expect(screen.getAllByRole("menuitem")[0]).toHaveTextContent("收藏");
  expect(screen.queryByRole("menuitem", { name: "移出分组" })).toBeNull();
  fireEvent.keyDown(window, { key: "ArrowDown" });
  expect(screen.getByRole("menuitem", { name: "粘贴为纯文本" })).toHaveFocus();
  fireEvent.keyDown(window, { key: "ArrowDown" });
  expect(screen.getByRole("menuitem", { name: "粘贴" })).toHaveFocus();
  fireEvent.keyDown(window, { key: "ArrowDown" });
  expect(screen.getByRole("menuitem", { name: "预览" })).toHaveFocus();
  fireEvent.keyDown(window, { key: "ArrowDown" });
  expect(screen.getByRole("menuitem", { name: "编辑" })).toHaveFocus();
  fireEvent.keyDown(window, { key: "ArrowDown" });
  const trigger = screen.getByRole("menuitem", { name: "移至分组" });
  expect(trigger).toHaveFocus();
  fireEvent.keyDown(window, { key: "ArrowRight" });
  expect(screen.getByRole("menuitem", { name: "移出分组" })).toBeDisabled();
  expect(screen.getByRole("menuitem", { name: "工作" })).toHaveFocus();
  fireEvent.keyDown(window, { key: "ArrowLeft" });
  expect(trigger).toHaveFocus();
  expect(screen.queryByRole("menuitem", { name: "工作" })).toBeNull();
  fireEvent.keyDown(window, { key: "ArrowUp" });
  fireEvent.keyDown(window, { key: "ArrowUp" });
  screen.getByRole("menuitem", { name: "预览" }).blur();
  fireEvent.keyDown(window, { key: "Enter" });
  expect(await screen.findByRole("dialog")).toHaveTextContent("second");
  expect(ipc.perform).not.toHaveBeenCalled();
});
it.each([
  [1, "paste_plain"],
  [2, "paste"],
] as const)(
  "executes the menu action after %i down presses",
  async (steps, action) => {
    fireEvent.keyDown(window, { key: "ArrowRight" });
    fireEvent.keyDown(window, { key: "ArrowDown", metaKey: true });
    for (let i = 0; i < steps; i++)
      fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    fireEvent.keyDown(document.activeElement!, { key: "Enter" });
    await waitFor(() => expect(ipc.perform).toHaveBeenCalledTimes(1));
    expect(ipc.perform.mock.calls[0]?.[0]).toMatchObject({
      action,
      entry_ids: ["second"],
    });
  }
);
it("can favorite immediately by keyboard and ignores held Return", async () => {
  fireEvent.keyDown(window, { key: "ArrowDown", metaKey: true });
  fireEvent.keyDown(window, { key: "Enter", repeat: true });
  expect(ipc.mutate).not.toHaveBeenCalled();
  fireEvent.keyDown(window, { key: "Enter" });
  await waitFor(() => expect(ipc.mutate).toHaveBeenCalledTimes(1));
  expect(ipc.mutate.mock.calls[0]?.[0]).toEqual({
    op: "toggle_favorite",
    entry_ids: ["first"],
  });
  expect(screen.queryByRole("menu")).toBeNull();
  expect(ipc.perform).not.toHaveBeenCalled();
});
it("wraps to Delete from the first menu item without a mouse", async () => {
  fireEvent.contextMenu(screen.getByText("second"));
  fireEvent.keyDown(window, { key: "ArrowUp" });
  expect(screen.getByRole("menuitem", { name: "删除记录" })).toHaveFocus();
  fireEvent.keyDown(document.activeElement!, { key: "Enter" });
  await waitFor(() =>
    expect(ipc.mutate.mock.calls[0]?.[0]).toEqual({
      op: "delete_entries",
      entry_ids: ["second"],
    })
  );
  expect(ipc.perform).not.toHaveBeenCalled();
});
it("parks the whole panel between openings but leaves a pinned panel in place", async () => {
  const root = () => screen.getByLabelText("剪贴板历史");
  await act(async () => ipc.focus({ payload: false }));
  expect(root()).toHaveAttribute("data-open", "false");
  await act(async () => ipc.focus({ payload: true }));
  expect(root()).toHaveAttribute("data-open", "true");
  cleanup();
  ipc.readPrefs.mockResolvedValueOnce({
    panel_rows: 2,
    recording_enabled: true,
    pinned_panel: true,
  });
  render(<PanelApp />);
  await screen.findByText("first");
  await act(async () => ipc.focus({ payload: false }));
  expect(root()).toHaveAttribute("data-open", "true");
  await act(async () => ipc.focus({ payload: true }));
  ipc.visible.mockResolvedValueOnce(false);
  await act(async () => ipc.focus({ payload: false }));
  expect(root()).toHaveAttribute("data-open", "false");
});
it("anchors actions to the card during the slide and ignores a held menu shortcut", () => {
  const panel = document.querySelector(".clipboard-panel")!;
  const trigger = screen.getAllByLabelText("更多操作")[0]!;
  vi.spyOn(panel, "getBoundingClientRect").mockReturnValue(
    new DOMRect(0, 200, 900, 400)
  );
  vi.spyOn(trigger, "getBoundingClientRect").mockReturnValue(
    new DOMRect(250, 266, 24, 24)
  );
  fireEvent.keyDown(window, { key: "ArrowDown", metaKey: true });
  expect(screen.getByRole("menu").style.top).toBe("56px");
  fireEvent.keyDown(window, { key: "ArrowDown", metaKey: true, repeat: true });
  expect(screen.getByRole("menuitem", { name: "收藏" })).toHaveFocus();
});

it("previews every pixel near a row boundary and saves the exact height once", async () => {
  const bar = screen.getByRole("separator", { name: "面板高度" });
  ipc.query.mockClear();
  ipc.geometry.mockResolvedValue(undefined);
  fireEvent.pointerDown(bar, { button: 0, pointerId: 7, screenY: 500 });
  for (let y = 480; y >= 306; y -= 6)
    fireEvent.pointerMove(bar, { pointerId: 7, screenY: y });
  await waitFor(() => expect(ipc.geometry).toHaveBeenCalledWith(0, 668));
  fireEvent(window, new Event("resize"));
  expect(ipc.query).not.toHaveBeenCalled();
  expect(ipc.patch).not.toHaveBeenCalled();
  fireEvent.pointerUp(bar, { pointerId: 7, screenY: 305 });
  await waitFor(() => expect(ipc.patch).toHaveBeenCalledTimes(1));
  expect(ipc.patch).toHaveBeenCalledWith(
    expect.objectContaining({ panel_height: 669 })
  );
});
it("scrolls vertically and navigates by row even when only one row fits", async () => {
  cleanup();
  ipc.layout.mockResolvedValueOnce({
    columns: 6,
    visible_rows: 1,
    row_height: 225,
    panel_width: 1512,
    panel_height: 329,
    min_height: 305,
    max_height: 900,
  });
  const items = Array.from({ length: 18 }, (_, i) => ({
    ...cards[0],
    id: String(i),
    preview: "clip " + i,
  }));
  ipc.query.mockResolvedValue({ ...page, items, total_estimate: items.length });
  render(<PanelApp />);
  await screen.findByText("clip 0");
  const rail = document.querySelector<HTMLElement>(".clipboard-grid-wrap")!;
  rail.scrollBy = vi.fn();
  fireEvent.wheel(rail, { deltaY: 100 });
  expect(rail.scrollBy).toHaveBeenCalledWith(
    expect.objectContaining({ top: 100 })
  );
  expect(document.querySelector(".clipboard-grid")).toHaveStyle({
    gap: "24px",
    gridTemplateColumns: "repeat(6, minmax(0, 1fr))",
  });
  fireEvent.keyDown(window, { key: "ArrowRight" });
  fireEvent.keyDown(window, { key: "ArrowDown" });
  expect(screen.getByText("clip 7").closest("article")).toHaveFocus();
  fireEvent.keyDown(window, { key: "ArrowUp" });
  expect(screen.getByText("clip 1").closest("article")).toHaveFocus();
  fireEvent.scroll(rail, { target: { scrollTop: 249 } });
  expect(screen.getByText("clip 7").closest("article")).toHaveAttribute(
    "data-selected",
    "true"
  );
});
it("covers the entire viewport in dense layouts without requesting more than 64 per page", async () => {
  cleanup();
  ipc.layout.mockResolvedValueOnce({
    columns: 10,
    visible_rows: 8,
    row_height: 108,
    panel_width: 1780,
    panel_height: 1042,
    min_height: 188,
    max_height: 1200,
  });
  ipc.query.mockClear().mockImplementation(async ({ limit, cursor }) => {
    const start = Number(cursor);
    return {
      ...page,
      items: Array.from({ length: limit }, (_, i) => ({
        ...cards[0],
        id: String(start + i),
        preview: "dense " + (start + i),
      })),
      total_estimate: 1000,
      next_cursor: String(start + limit),
    };
  });
  render(<PanelApp />);
  await screen.findByText("dense 79");
  expect(ipc.query.mock.calls.every(([q]) => q.limit <= 64)).toBe(true);
  expect(screen.getAllByRole("article").length).toBeLessThanOrEqual(100);
  fireEvent.scroll(document.querySelector(".clipboard-grid-wrap")!, {
    target: { scrollTop: 1220 },
  });
  await screen.findByText("dense 179");
});
it("restores the saved height if a pending resize returns to its starting point", async () => {
  let done!: () => void;
  ipc.geometry.mockReturnValueOnce(
    new Promise<void>((resolve) => {
      done = resolve;
    })
  );
  const bar = screen.getByRole("separator", { name: "面板高度" });
  fireEvent.pointerDown(bar, { button: 0, pointerId: 2, screenY: 400 });
  fireEvent.pointerMove(bar, { pointerId: 2, screenY: 345 });
  await waitFor(() => expect(ipc.geometry).toHaveBeenCalledTimes(1));
  fireEvent.pointerMove(bar, { pointerId: 2, screenY: 400 });
  fireEvent.pointerUp(bar, { pointerId: 2, screenY: 400 });
  await act(async () => done());
  expect(ipc.geometry).toHaveBeenLastCalledWith(0);
  expect(ipc.patch).not.toHaveBeenCalled();
});
it("reveals more rows while dragging and clips the next row again on cancel", async () => {
  cleanup();
  ipc.layout.mockResolvedValueOnce({
    columns: 6,
    visible_rows: 1,
    row_height: 140,
    panel_width: 1512,
    panel_height: 220,
    min_height: 220,
    max_height: 900,
  });
  render(<PanelApp />);
  await screen.findByText("first");
  const bar = screen.getByRole("separator", { name: "面板高度" });
  const rail = document.querySelector<HTMLElement>(".clipboard-grid-wrap")!;
  expect(rail.style.maxHeight).toBe("160px");
  ipc.query.mockClear();
  fireEvent.pointerDown(bar, { button: 0, pointerId: 3, screenY: 400 });
  fireEvent.pointerMove(bar, { pointerId: 3, screenY: 230 });
  await waitFor(() => expect(rail.style.maxHeight).toBe(""));
  expect(ipc.query).not.toHaveBeenCalled();
  fireEvent.pointerCancel(bar, { pointerId: 3 });
  await waitFor(() => expect(rail.style.maxHeight).toBe("160px"));
  expect(ipc.patch).not.toHaveBeenCalled();
});
it("fits six columns and four rows in the previous 50-card laptop budget", async () => {
  cleanup();
  ipc.layout.mockResolvedValueOnce({
    columns: 6,
    visible_rows: 4,
    row_height: 140,
    panel_width: 1512,
    panel_height: 712,
    min_height: 220,
    max_height: 950,
  });
  render(<PanelApp />);
  await screen.findByText("first");
  const limit =
    ipc.query.mock.calls[ipc.query.mock.calls.length - 1]?.[0].limit;
  expect(limit).toBeGreaterThanOrEqual(36);
  expect(limit).toBeLessThanOrEqual(50);
  expect(limit % 6).toBe(0);
});
it("keeps six-column scrolling within one fetch per three rows", async () => {
  cleanup();
  ipc.layout.mockResolvedValueOnce({
    columns: 6,
    visible_rows: 4,
    row_height: 140,
    panel_width: 1512,
    panel_height: 712,
    min_height: 220,
    max_height: 950,
  });
  ipc.query.mockImplementation(async ({ limit, cursor }) => ({
    ...page,
    total_estimate: 500,
    items: Array.from({ length: limit }, (_, i) => ({
      ...cards[0],
      id: String(i + Number(cursor)),
      preview: "row item " + (i + Number(cursor)),
    })),
  }));
  render(<PanelApp />);
  await screen.findByText("row item 0");
  const rail = document.querySelector(".clipboard-grid-wrap")!;
  ipc.query.mockClear();
  for (let row = 1; row <= 12; row++) {
    await act(async () => {
      fireEvent.scroll(rail, { target: { scrollTop: row * 164 } });
    });
    expect(screen.getByText("row item " + row * 6)).toBeVisible();
    expect(screen.getByText("row item " + (row * 6 + 23))).toBeVisible();
  }
  expect(ipc.query.mock.calls.length).toBeLessThanOrEqual(4);
});

it("shows the content type even when compact cards hide their footer", async () => {
  ipc.query.mockResolvedValue({
    ...page,
    items: [cards[0], { ...cards[1], kind: "image" }],
  });
  await act(async () => ipc.changed());
  for (const label of ["文本", "图片"]) {
    expect(
      screen.getByTitle(label).closest(".clipboard-card-header")
    ).toBeTruthy();
    expect(screen.getByTitle(label).querySelector("svg")).toBeTruthy();
  }
});

it("uses Command for groups and Control for quick paste, never Option on macOS", async () => {
  fireEvent.keyDown(window, { key: "3", code: "Digit3", metaKey: true });
  await waitFor(() =>
    expect(ipc.query.mock.lastCall?.[0]).toMatchObject({
      group: "group:work",
    })
  );
  await screen.findByText("second");
  ipc.query.mockClear();
  for (const mods of [
    { altKey: true },
    { ctrlKey: true, metaKey: true },
    { ctrlKey: true, repeat: true },
    { ctrlKey: true, shiftKey: true },
  ]) {
    fireEvent.keyDown(window, { key: "2", code: "Digit2", ...mods });
  }
  expect(ipc.perform).not.toHaveBeenCalled();
  fireEvent.keyDown(window, { key: "2", code: "Digit2", ctrlKey: true });
  expect(ipc.perform.mock.calls[0]?.[0]).toMatchObject({
    entry_ids: ["second"],
    action: "paste",
  });
  expect(ipc.query).not.toHaveBeenCalled();
});

it("hints only the held modifier's targets and clears on release or focus loss", async () => {
  const digits = (scope: string) =>
    Array.from(document.querySelectorAll(scope + " kbd"), (k) => k.textContent);
  expect(digits(".clipboard-card")).toEqual([]);
  fireEvent.keyDown(window, { key: "Meta", metaKey: true });
  expect(digits(".clipboard-chip")).toEqual(["1", "2", "3"]);
  expect(digits(".clipboard-card")).toEqual([]);
  fireEvent.keyUp(window, { key: "Meta" });
  expect(digits(".clipboard-chip")).toEqual([]);
  fireEvent.keyDown(window, { key: "Control", ctrlKey: true });
  expect(digits(".clipboard-card")).toEqual(["1", "2"]);
  fireEvent.blur(window);
  expect(digits(".clipboard-card")).toEqual([]);
  fireEvent.keyDown(window, { key: "Control", ctrlKey: true });
  await act(async () => ipc.focus({ payload: false }));
  expect(digits(".clipboard-card")).toEqual([]);
});

it("does not reveal an empty loading frame before the first page arrives", async () => {
  cleanup();
  let finish!: (p: typeof page) => void;
  ipc.query.mockClear().mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    })
  );
  render(<PanelApp />);
  await waitFor(() => expect(ipc.query).toHaveBeenCalled());
  const root = screen.getByLabelText("剪贴板历史");
  expect(root).toHaveAttribute("data-open", "false");
  await act(async () => finish(page));
  expect(await screen.findByText("first")).toBeVisible();
  expect(root).toHaveAttribute("data-open", "true");
});

it("defers history queries while the prewarmed panel is hidden", async () => {
  cleanup();
  ipc.query.mockClear();
  ipc.focused.mockResolvedValueOnce(false);
  await act(async () => {
    render(<PanelApp />);
  });
  expect(ipc.query).not.toHaveBeenCalled();
  await act(async () => ipc.focus({ payload: true }));
  expect(await screen.findByText("first")).toBeVisible();
  expect(ipc.query).toHaveBeenCalledTimes(1);
});

it("waits for the next wake to refresh history after leaving a group", async () => {
  fireEvent.keyDown(window, { key: "3", code: "Digit3", metaKey: true });
  await waitFor(() =>
    expect(ipc.query.mock.lastCall?.[0].group).toBe("group:work")
  );
  ipc.query.mockClear();
  await act(async () => ipc.focus({ payload: false }));
  await act(async () => ipc.changed());
  expect(ipc.query).not.toHaveBeenCalled();
  await act(async () => ipc.focus({ payload: true }));
  expect(ipc.query).toHaveBeenCalledTimes(1);
  expect(ipc.query.mock.lastCall?.[0].group).toBe("history");
});

it("keeps stale cards parked and non-actionable until a warm wake refreshes", async () => {
  await act(async () => ipc.focus({ payload: false }));
  let finish!: (p: typeof page) => void;
  ipc.query.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    })
  );
  await act(async () => ipc.focus({ payload: true }));
  const root = screen.getByLabelText("剪贴板历史");
  fireEvent.keyDown(window, { key: "1", ctrlKey: true });
  expect(ipc.perform).not.toHaveBeenCalled();
  expect(root).toHaveAttribute("data-open", "false");
  await act(async () => finish({ ...page, items: [...cards].reverse() }));
  expect(root).toHaveAttribute("data-open", "true");
  fireEvent.keyDown(window, { key: "1", ctrlKey: true });
  expect(ipc.perform.mock.lastCall?.[0].entry_ids).toEqual(["second"]);
});

it("recovers from unavailable initial preferences when reopened", async () => {
  cleanup();
  ipc.readPrefs.mockRejectedValueOnce(new Error("偏好暂不可用"));
  render(<PanelApp />);
  await screen.findByText("偏好暂不可用");
  await act(async () => ipc.focus({ payload: false }));
  await act(async () => ipc.focus({ payload: true }));
  expect(await screen.findByText("first")).toBeVisible();
});

it("edits the clicked card without pasting, keeping a failed edit open", async () => {
  ipc.mutate.mockRejectedValueOnce({ message: "记录已变化" });
  fireEvent.click(screen.getAllByLabelText("更多操作")[1]!);
  fireEvent.click(screen.getByRole("menuitem", { name: "编辑" }));
  const input = await screen.findByLabelText("编辑内容");
  expect(input).toHaveValue("second");
  expect(screen.queryByRole("button", { name: /粘贴副本/ })).toBeNull();
  fireEvent.change(input, { target: { value: "updated" } });
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  expect(await screen.findByText("记录已变化")).toBeVisible();
  expect(input).toHaveValue("updated");
  fireEvent.click(screen.getByRole("button", { name: "保存" }));
  await waitFor(() => expect(screen.queryByLabelText("编辑内容")).toBeNull());
  expect(ipc.mutate.mock.lastCall?.[0]).toEqual({
    op: "edit_entry",
    entry_id: "second",
    revision: 1,
    text: "updated",
  });
  expect(ipc.perform).not.toHaveBeenCalled();
});
it("keeps image menus read-only and Shift+Enter pastes plain text", async () => {
  fireEvent.keyDown(window, { key: "Enter", shiftKey: true });
  expect(ipc.perform.mock.calls[0]?.[0].action).toBe("paste_plain");
  ipc.query.mockResolvedValue({
    ...page,
    items: [{ ...cards[0], kind: "image" }],
  });
  await act(async () => ipc.changed());
  fireEvent.click(screen.getByLabelText("更多操作"));
  expect(screen.queryByRole("menuitem", { name: "编辑" })).toBeNull();
});

it("parks the current frame synchronously before a rapid native re-open", async () => {
  const root = screen.getByLabelText("剪贴板历史");
  let parked: string | undefined;
  await act(async () => {
    ipc.focus({ payload: false });
    parked = root.dataset.open;
    ipc.focus({ payload: true });
  });
  expect(parked).toBe("false");
  expect(root).toHaveAttribute("data-open", "true");
});

it("cancels a card edit directly without writing anything", async () => {
  fireEvent.contextMenu(screen.getByText("first"));
  fireEvent.click(screen.getByRole("menuitem", { name: "编辑" }));
  const input = await screen.findByLabelText("编辑内容");
  fireEvent.change(input, { target: { value: "new" } });
  fireEvent.keyDown(input, { key: "Escape" });
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(ipc.mutate).not.toHaveBeenCalled();
});

it("closes just the group submenu on Escape and can move with Enter", () => {
  fireEvent.contextMenu(screen.getByText("second"));
  const trigger = screen.getByRole("menuitem", { name: "移至分组" });
  trigger.focus();
  fireEvent.keyDown(window, { key: "Enter" });
  expect(screen.getByRole("menuitem", { name: "工作" })).toHaveFocus();
  fireEvent.keyDown(window, { key: "Escape" });
  expect(trigger).toHaveFocus();
  expect(trigger).toHaveAttribute("aria-expanded", "false");
  fireEvent.keyDown(window, { key: "ArrowRight" });
  fireEvent.keyDown(window, { key: "Enter" });
  expect(ipc.mutate.mock.calls[0]?.[0]).toEqual({
    op: "add_to_group",
    group_id: "work",
    entry_ids: ["second"],
  });
});
it("parks a pinned panel if it is hidden after losing focus", async () => {
  cleanup();
  ipc.visible.mockResolvedValue(true);
  ipc.readPrefs.mockResolvedValueOnce({
    panel_rows: 2,
    recording_enabled: true,
    pinned_panel: true,
  });
  render(<PanelApp />);
  await screen.findByText("first");
  const root = screen.getByLabelText("剪贴板历史");
  await act(async () => ipc.focus({ payload: false }));
  expect(root).toHaveAttribute("data-open", "true");
  ipc.visible.mockResolvedValue(false);
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  try {
    await act(async () =>
      document.dispatchEvent(new Event("visibilitychange"))
    );
    expect(root).toHaveAttribute("data-open", "false");
  } finally {
    hidden.mockRestore();
  }
});
it("can return from search with the documented focus shortcut", () => {
  fireEvent.keyDown(window, { key: "F6" });
  const search = screen.getByLabelText("搜索");
  expect(search).toHaveFocus();
  fireEvent.keyDown(search, { key: "F6", shiftKey: true });
  expect(screen.getAllByRole("article")[0]).toHaveFocus();
});
