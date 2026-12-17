import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";
import {
  render,
  waitFor,
  cleanup,
  act,
  fireEvent,
} from "@testing-library/react";
import { getCurrentWindow, currentMonitor } from "@tauri-apps/api/window";
import { events } from "@/lib/bindings";
import * as api from "@/lib/api";

vi.mock("@tauri-apps/api/window", () => ({
  currentMonitor: vi.fn(() =>
    Promise.resolve({
      position: { x: 0, y: 0 },
      size: { width: 1920, height: 1080 },
      scaleFactor: 1,
    })
  ),
  getCurrentWindow: vi.fn(() => ({
    startDragging: vi.fn(),
    setIgnoreCursorEvents: vi.fn(() => Promise.resolve()),
    setSize: vi.fn(() => Promise.resolve()),
    setPosition: vi.fn(() => Promise.resolve()),
    scaleFactor: vi.fn(() => Promise.resolve(1)),
    outerSize: vi.fn(() => Promise.resolve({ width: 200, height: 200 })),
    outerPosition: vi.fn(() => Promise.resolve({ x: 0, y: 0 })),
    onMoved: vi.fn(() => Promise.resolve(() => {})),
  })),
  LogicalSize: class {
    constructor(
      public width: number,
      public height: number
    ) {}
  },
  LogicalPosition: class {
    constructor(
      public x: number,
      public y: number
    ) {}
  },
}));

vi.mock("@/lib/api", () => ({
  getPetSettings: vi.fn(() => Promise.resolve({ pet_type: "robot" })),
  updatePetSettings: vi.fn(() => Promise.resolve({})),
  getPetGatewayState: vi.fn(() =>
    Promise.resolve({ state: "stopped", today: { requests: 0, cost: 0 } })
  ),
  getPetGatewayStateLite: vi.fn(() => Promise.resolve({ state: "stopped" })),
  getPetMemory: vi.fn(() => Promise.resolve("{}")),
  savePetMemory: vi.fn(() => Promise.resolve(true)),
  getPetChatHistory: vi.fn(() => Promise.resolve("[]")),
  savePetChatHistory: vi.fn((h: string) => Promise.resolve(h)),
  petChat: vi.fn(() => Promise.resolve("hello")),
  petProactiveChat: vi.fn(() => Promise.resolve("hello")),
  getPetClickThrough: vi.fn(() => Promise.resolve(false)),
  showPetContextMenu: vi.fn(() => Promise.resolve(null)),
}));

vi.mock("@/lib/bindings", () => ({
  events: Object.fromEntries(
    [
      "petSettingsChanged",
      "petBubble",
      "petGatewayStateChanged",
      "petMemoryReset",
      "petChatUpdated",
      "petMemoryChanged",
      "petClickThroughChanged",
    ].map((key) => [key, { listen: vi.fn(() => Promise.resolve(() => {})) }])
  ),
}));

import { PetApp } from "./PetApp";

describe("PetApp", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
    vi.mocked(getCurrentWindow).mockReset();
  });

  function openPet(start = { x: 800, y: 600 }, scale = 2) {
    const win = getCurrentWindow();
    vi.mocked(getCurrentWindow).mockReturnValue(win);
    vi.mocked(win.scaleFactor).mockResolvedValue(scale);
    let position = start;
    vi.mocked(win.outerPosition).mockImplementation(
      async () => position as Awaited<ReturnType<typeof win.outerPosition>>
    );
    vi.mocked(win.setPosition).mockImplementation(async (p) => {
      if ("x" in p)
        position = { x: Math.round(p.x * scale), y: Math.round(p.y * scale) };
    });
    // Simulate four lines per page in jsdom, which doesn't lay out text.
    vi.spyOn(Element.prototype, "scrollHeight", "get").mockImplementation(
      function (this: Element) {
        return Math.ceil((this.textContent?.length ?? 0) / 6) * 20;
      }
    );
    const { container } = render(<PetApp />);
    const receive = vi.mocked(events.petBubble.listen).mock.calls[0][0];
    const emit = (text: string, type = "chat") =>
      act(() =>
        receive({
          event: "pet-bubble",
          id: 1,
          payload: { text, text_zh: text, type },
        })
      );
    return { win, container, emit, position: () => position };
  }

  it.each([1, 1.25, 1.5, 1.75, 2])(
    "restores the exact pixel position after reading at %sx scale",
    async (scale) => {
      const start = { x: 800, y: 600 };
      const { container, emit, win, position } = openPet(start, scale);
      emit("这是一段需要翻页的文字。".repeat(6));
      await waitFor(() => expect(win.setPosition).toHaveBeenCalledOnce());
      expect(position().x).toBeLessThan(start.x);
      fireEvent.click(container.querySelector(".bubble-text")!);
      await waitFor(() => expect(win.setPosition).toHaveBeenCalledTimes(2));
      expect(position()).toEqual(start);
    }
  );

  it.each(["你好", "这是一条需要翻页的回复。".repeat(5)])(
    "dismisses a visible bubble on a pet click and only pokes on the next click (%#)",
    (text) => {
      const { container, emit } = openPet();
      const pet = container.querySelector(".pet-art")!;
      emit(text);
      expect(container.querySelector(".bubble")).toBeInTheDocument();
      fireEvent.mouseDown(pet);
      fireEvent.mouseUp(pet);
      expect(container.querySelector(".bubble")).not.toBeInTheDocument();
      expect(pet).not.toHaveAttribute("data-state", "poke");
      fireEvent.mouseDown(pet);
      fireEvent.mouseUp(pet);
      expect(pet).toHaveAttribute("data-state", "poke");
    }
  );

  it("preserves a reply while dragging and opens chat without a new poke on double click", () => {
    const { win, container, emit } = openPet();
    const pet = container.querySelector(".pet-art")!;
    emit("你好");
    fireEvent.mouseDown(pet, { clientX: 20 });
    fireEvent.mouseMove(window, { clientX: 40 });
    fireEvent.mouseUp(window, { clientX: 40 });
    expect(win.startDragging).toHaveBeenCalledOnce();
    expect(container.querySelector(".bubble-text")).toHaveTextContent("你好");
    for (const detail of [1, 2]) {
      fireEvent.mouseDown(pet, { detail });
      fireEvent.mouseUp(pet, { detail });
    }
    fireEvent.doubleClick(pet);
    expect(container.querySelector(".chat-input")).toBeInTheDocument();
    expect(container.querySelector(".bubble")).not.toBeInTheDocument();
  });

  it("restores the small window even when top-left clamping prevented any movement", async () => {
    const monitor = await currentMonitor();
    vi.mocked(currentMonitor).mockResolvedValueOnce({
      ...monitor!,
      workArea: { position: monitor!.position, size: monitor!.size },
    });
    const { win, emit, position } = openPet({ x: 0, y: 0 });
    emit("一段话。".repeat(15));
    await waitFor(() => expect(win.setSize).toHaveBeenCalled());
    expect(position()).toEqual({ x: 0, y: 0 });
    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() =>
      expect(win.setSize).toHaveBeenLastCalledWith(
        expect.objectContaining({ width: 140, height: 200 })
      )
    );
  });

  it("does not save the temporary reading position as a user move", async () => {
    const { win, emit } = openPet();
    const moved = vi.mocked(win.onMoved).mock.calls[0][0];
    vi.mocked(win.setSize).mockImplementationOnce(async () => {
      // Native resize can emit an intermediate move before the final setPosition.
      moved({ event: "move", id: 0, payload: await win.outerPosition() });
    });
    emit("先阅读。".repeat(10));
    await waitFor(() => expect(win.setPosition).toHaveBeenCalled());
    moved({ event: "move", id: 0, payload: await win.outerPosition() });
    await new Promise((resolve) => setTimeout(resolve, 350));
    expect(api.updatePetSettings).not.toHaveBeenCalled();
  });

  it("keeps the actual chat reply when an alert arrives while waiting for the model", async () => {
    const { container, emit } = openPet();
    const reply = "实际回复。".repeat(12);
    vi.mocked(api.petChat).mockResolvedValueOnce(reply);
    fireEvent.doubleClick(container.querySelector(".pet-container")!);
    const input = container.querySelector("input")!;
    fireEvent.change(input, { target: { value: "hello" } });
    fireEvent.keyDown(input, { key: "Enter" });
    emit("提醒", "cc-waiting");
    await waitFor(() =>
      expect(container.querySelector(".bubble-text")).toHaveTextContent(
        "实际回复"
      )
    );
    fireEvent.keyDown(window, { key: "Escape" });
    expect(container.querySelector(".bubble-text")).toHaveTextContent("提醒");
  });

  it("keeps a long reply readable across incoming alerts and restores the window at 2x scale", async () => {
    const { win, container, emit, position } = openPet();
    const first = "第一段文字，先看完这一段。";
    const second = "第二段文字，在下一页显示。";
    emit(first + second);
    await waitFor(() =>
      expect(container.querySelector(".bubble-text")?.textContent).toBe(first)
    );
    await waitFor(() => expect(position()).toEqual({ x: 692, y: 408 }));
    fireEvent.keyDown(window, { key: "ArrowRight" });
    emit("重要提示", "cc-waiting");
    expect(container.querySelector(".bubble-text")?.textContent).toBe(second);
    fireEvent.keyDown(window, { key: "Escape" });
    expect(container.querySelector(".bubble-text")?.textContent).toBe(
      "重要提示"
    );
    fireEvent.click(container.querySelector(".bubble-text")!);
    await waitFor(() => expect(position()).toEqual({ x: 800, y: 600 }));
    expect(win.setSize).toHaveBeenLastCalledWith(
      expect.objectContaining({ width: 140, height: 200 })
    );
  });

  it("renders the pet container and initial robot pet", async () => {
    const { container } = render(<PetApp />);
    await waitFor(() => {
      expect(container.querySelector(".pet-container")).toBeInTheDocument();
    });
    expect(container.querySelector("svg")).toBeInTheDocument();
  });

  it("loads saved pet settings on mount", async () => {
    vi.mocked(api.getPetSettings).mockResolvedValueOnce({
      pet_type: "fox",
    } as any);
    const { container } = render(<PetApp />);
    await waitFor(() => {
      expect(api.getPetSettings).toHaveBeenCalled();
    });
    expect(container.querySelector(".pet-container")).toBeInTheDocument();
  });

  it("falls back to the local error text when the backend refuses a proactive call", async () => {
    vi.mocked(api.getPetGatewayStateLite).mockResolvedValue({
      state: "running",
      last_error: {
        message: "upstream 502",
        provider: "Kimi",
        timestamp: new Date().toISOString(),
      },
    });
    vi.mocked(api.petProactiveChat).mockRejectedValue({
      code: "PET_CIRCUIT_OPEN",
      message: "paused",
    });
    const { findByText } = render(<PetApp />);
    expect(await findByText("Kimi: upstream 502")).toBeInTheDocument();
    await waitFor(() => expect(api.petProactiveChat).toHaveBeenCalledTimes(1));
    // 主动调用绝不能走用户聊天那条不限速的命令
    expect(api.petChat).not.toHaveBeenCalled();
  });
});
