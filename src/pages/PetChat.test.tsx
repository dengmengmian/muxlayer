import {
  act,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "@/lib/api";
import { renderPage } from "@/components/test-utils";
import { PetSettings } from "./settings/PetSettings";
import { PetChat } from "./PetChat";

vi.mock("@/lib/api");

const { listeners } = vi.hoisted(() => ({
  listeners: {} as Record<string, (event: { payload: unknown }) => void>,
}));
vi.mock("@/lib/bindings", () => ({
  events: Object.fromEntries(
    [
      "petSettingsChanged",
      "petChatUpdated",
      "petMemoryChanged",
      "petClickThroughChanged",
    ].map((key) => [
      key,
      {
        listen: (callback: (event: { payload: unknown }) => void) => {
          listeners[key] = callback;
          return Promise.resolve(() => {});
        },
      },
    ])
  ),
}));

const pet = { pet_type: "robot", visible: true, proactive_enabled: true };
const history = JSON.stringify([{ role: "user", content: "早上好", ts: 1 }]);

beforeEach(() => {
  vi.resetAllMocks();
  vi.mocked(api.getPetSettings).mockResolvedValue(pet as never);
  vi.mocked(api.getPetChatHistory).mockResolvedValue(history);
  vi.mocked(api.getPetMemory).mockResolvedValue(
    '{"name":"小李","_topic_at":"x"}'
  );
  vi.mocked(api.savePetChatHistory).mockImplementation(async (value) => value);
  vi.mocked(api.savePetMemory).mockResolvedValue(true);
  vi.mocked(api.getPetClickThrough).mockResolvedValue(false);
});

describe("PetChat", () => {
  it("显示聊天记录，桌宠那边的新消息实时出现", async () => {
    renderPage(<PetChat />);
    expect(await screen.findByText("早上好")).toBeVisible();
    act(() =>
      listeners.petChatUpdated({
        payload: JSON.stringify([
          { role: "assistant", content: "早呀", ts: 2 },
        ]),
      })
    );
    expect(screen.getByText("早呀")).toBeVisible();
  });

  it.each([{ visible: false }, { proactive_enabled: false }])(
    "关闭后仍能手动聊天，但不再调用 AI 提取记忆 %o",
    async (patch) => {
      vi.mocked(api.getPetSettings).mockResolvedValue({
        ...pet,
        ...patch,
      } as never);
      vi.mocked(api.petChat).mockResolvedValue("在");
      vi.mocked(api.petProactiveChat).mockResolvedValue("NONE");
      renderPage(<PetChat />);
      await screen.findByText("早上好");
      fireEvent.change(screen.getByLabelText("说点什么"), {
        target: { value: "在吗" },
      });
      await act(async () =>
        fireEvent.click(screen.getByRole("button", { name: "发送" }))
      );
      expect(api.petChat).toHaveBeenCalledOnce();
      expect(api.savePetChatHistory).toHaveBeenCalledTimes(2);
      expect(api.petProactiveChat).not.toHaveBeenCalled();
    }
  );

  it("发送失败只显示原因，不混进聊天记录", async () => {
    vi.mocked(api.petChat).mockRejectedValue({ code: "GATEWAY_NOT_RUNNING" });
    renderPage(<PetChat />);
    await screen.findByText("早上好");
    fireEvent.change(screen.getByLabelText("说点什么"), {
      target: { value: "在吗" },
    });
    fireEvent.click(screen.getByRole("button", { name: "发送" }));
    expect(await screen.findByText("先启动网关哦")).toBeVisible();
    for (const [saved] of vi.mocked(api.savePetChatHistory).mock.calls) {
      expect(saved).not.toContain("先启动网关");
    }
  });

  it("编辑记忆时保留内部字段", async () => {
    renderPage(<PetChat />);
    fireEvent.click(await screen.findByRole("button", { name: "编辑记忆" }));
    fireEvent.change(screen.getByLabelText("内容 1"), {
      target: { value: "小王" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() =>
      expect(api.savePetMemory).toHaveBeenCalledWith(
        JSON.stringify({ _topic_at: "x", name: "小王" })
      )
    );
  });

  it("清空聊天要确认", async () => {
    renderPage(<PetChat />);
    fireEvent.click(await screen.findByRole("button", { name: "清空聊天" }));
    expect(api.savePetChatHistory).not.toHaveBeenCalled();
    fireEvent.click(
      within(screen.getByRole("dialog")).getByRole("button", { name: "清空" })
    );
    expect(await screen.findByText("还没聊过")).toBeVisible();
    expect(api.savePetChatHistory).toHaveBeenCalledWith("[]");
  });

  it("读不到记录时不显示成没聊过", async () => {
    vi.mocked(api.getPetChatHistory).mockRejectedValue({ message: "坏了" });
    renderPage(<PetChat />);
    expect(await screen.findByText("读不到聊天记录")).toBeVisible();
    expect(screen.queryByText("还没聊过")).toBeNull();
  });
});

describe("PetSettings", () => {
  it("主动说话被暂停时说明失败几次、多久后再试", async () => {
    vi.mocked(api.getPetProactiveStatus).mockResolvedValue({
      state: "circuit_open",
      consecutive_failures: 5,
      retry_after_secs: 600,
    });
    renderPage(<PetSettings />);
    expect(
      await screen.findByText(/连续失败 5 次.*10 分钟后再试/)
    ).toBeVisible();
  });

  it("关掉主动说话、换样子、隐藏分别保存", async () => {
    vi.mocked(api.getPetProactiveStatus).mockResolvedValue({
      state: "ready",
      consecutive_failures: 0,
      retry_after_secs: null,
    });
    vi.mocked(api.updatePetSettings).mockImplementation(
      async (patch) => ({ ...pet, ...patch }) as never
    );
    vi.mocked(api.setPetVisible).mockResolvedValue({
      ...pet,
      visible: false,
    } as never);
    renderPage(<PetSettings />);
    fireEvent.click(
      await screen.findByRole("switch", { name: "让它主动说话" })
    );
    await waitFor(() =>
      expect(api.updatePetSettings).toHaveBeenCalledWith({
        proactive_enabled: false,
      })
    );
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "章鱼" })).toBeEnabled()
    );
    fireEvent.click(screen.getByRole("button", { name: "章鱼" }));
    await waitFor(() =>
      expect(api.updatePetSettings).toHaveBeenCalledWith({
        pet_type: "octopus",
      })
    );
    const visible = screen.getByRole("switch", { name: "在桌面上显示" });
    await waitFor(() => expect(visible).toBeEnabled());
    fireEvent.click(visible);
    await waitFor(() =>
      expect(visible).toHaveAttribute("aria-checked", "false")
    );
  });
});
