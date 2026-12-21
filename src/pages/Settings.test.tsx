import {
  act,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { disable, enable, isEnabled } from "@tauri-apps/plugin-autostart";
import { check } from "@tauri-apps/plugin-updater";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "@/lib/api";
import { openClipboardSettings, setClipboardEnabled } from "@/clipboard/api";
import { renderPage } from "@/components/test-utils";
import type { GatewaySettings, WakeStatus } from "@/lib/bindings";
import { useClients } from "@/store/clients";
import { __resetGlobalStoresForTest } from "@/store/global";
import { useLines } from "@/store/lines";
import { saveSettings } from "./settings/saveSettings";
import {
  client,
  gatewaySettings,
  gatewayStatus,
} from "./settings/testFixtures";
import { SettingsHome } from "./SettingsHome";

vi.mock("@/lib/api");
const clipboard = vi.hoisted(() => ({
  enabled: true,
  refresh: () => {},
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, refresh: () => void) => {
    if (name === "clipboard-preferences-changed") clipboard.refresh = refresh;
    return () => {};
  },
}));
vi.mock("@/clipboard/api", () => ({
  openClipboardSettings: vi.fn().mockResolvedValue(undefined),
  fetchClipboardStatus: async () => ({
    recording_enabled: clipboard.enabled,
    capabilities: { supported: true },
  }),
  setClipboardEnabled: vi.fn(async (enabled: boolean) => {
    clipboard.enabled = enabled;
    return enabled;
  }),
}));
vi.mock("@tauri-apps/plugin-autostart", () => ({
  isEnabled: vi.fn(),
  enable: vi.fn(),
  disable: vi.fn(),
}));
vi.mock("@tauri-apps/plugin-updater", () => ({ check: vi.fn() }));
vi.mock("@tauri-apps/plugin-process", () => ({ relaunch: vi.fn() }));
vi.mock("@tauri-apps/api/app", () => ({
  getVersion: () => Promise.resolve("1.2.3"),
}));

const wake = (over: Partial<WakeStatus> = {}): WakeStatus => ({
  supported: true,
  platform: "macos",
  enabled: true,
  request_control: true,
  active: true,
  active_requests: 2,
  mode: "request",
  cooldown_remaining: 0,
  elapsed_seconds: 60,
  keep_display_awake: false,
  last_error: null,
  ...over,
});

let stored: GatewaySettings;
const open = (section: string) =>
  renderPage(<SettingsHome />, {
    path: "/settings/:section/*",
    route: `/settings/${section}`,
  });
const click = (name: string) =>
  fireEvent.click(screen.getByRole("button", { name }));
const clickSwitch = async (name: string) =>
  fireEvent.click(await screen.findByRole("switch", { name }));

beforeEach(() => {
  vi.resetAllMocks();
  clipboard.enabled = true;
  localStorage.clear();
  __resetGlobalStoresForTest();
  stored = gatewaySettings();
  useClients.setState({
    value: [client("Codex", "connected"), client("Kimi", "not_connected")],
    error: null,
    refresh: vi.fn().mockResolvedValue(undefined),
  });
  useLines.setState({
    value: { lines: [], budget: "normal", unassigned_active: [] } as never,
    error: null,
  });
  vi.mocked(isEnabled).mockResolvedValue(false);
  vi.mocked(api.getGatewayStatus).mockResolvedValue(gatewayStatus());
  vi.mocked(api.getGatewaySettings).mockImplementation(async () => stored);
  vi.mocked(api.updateGatewaySettings).mockImplementation(async (patch) => {
    stored = { ...stored, ...patch } as GatewaySettings;
    return stored;
  });
  vi.mocked(api.getWakeStatus).mockResolvedValue(wake());
  vi.mocked(api.getGatewayAuthSettings).mockResolvedValue({
    token_path: "/tmp/token",
    masked_token: "ag_****1234",
  } as never);
  vi.mocked(api.listModelPricing).mockResolvedValue([]);
  vi.mocked(api.exportConfigJson).mockResolvedValue('{"名字":1}');
  vi.mocked(api.saveExportFile).mockResolvedValue("/tmp/Downloads/a.json");
});

describe("通用与外观", () => {
  it.skipIf(!__CLIPBOARD_HISTORY_ENABLED__)(
    "主设置能停用和重新启用剪贴板，并同步独立窗口的改动",
    async () => {
      open("clipboard");
      const toggle = await screen.findByRole("switch", {
        name: "启用剪贴板",
      });
      expect(toggle).toBeChecked();
      fireEvent.click(toggle);
      expect(setClipboardEnabled).toHaveBeenCalledWith(false);
      await waitFor(() => expect(toggle).not.toBeChecked());
      expect(screen.getByRole("button", { name: "剪贴板设置" })).toBeEnabled();
      fireEvent.click(toggle);
      expect(setClipboardEnabled).toHaveBeenCalledWith(true);
      await waitFor(() => expect(toggle).toBeChecked());
      clipboard.enabled = false;
      await act(async () => clipboard.refresh());
      expect(toggle).not.toBeChecked();
    }
  );

  it.skipIf(!__CLIPBOARD_HISTORY_ENABLED__)(
    "快捷键注册失败时总开关保持关闭并可重试",
    async () => {
      clipboard.enabled = false;
      vi.mocked(setClipboardEnabled).mockRejectedValueOnce({
        message: "快捷键冲突",
      });
      open("clipboard");
      const toggle = await screen.findByRole("switch", {
        name: "启用剪贴板",
      });
      fireEvent.click(toggle);
      await waitFor(() => expect(toggle).toBeEnabled());
      expect(toggle).not.toBeChecked();
      fireEvent.click(toggle);
      await waitFor(() => expect(toggle).toBeChecked());
    }
  );

  it("剪贴板历史从通用移到桌宠下方的剪贴板菜单", async () => {
    open("general");
    await screen.findByText(/正在阻止休眠，有 2 个请求/);
    expect(screen.queryByRole("button", { name: "剪贴板设置" })).toBeNull();
    const pet = screen.getByRole("link", { name: "桌宠" });
    const clipboard = screen.queryByRole("link", { name: "剪贴板" });
    if (!__CLIPBOARD_HISTORY_ENABLED__) {
      expect(clipboard).toBeNull();
      return;
    }
    expect(pet.nextElementSibling).toBe(clipboard);
    fireEvent.click(clipboard!);
    expect(
      await screen.findByRole("switch", { name: "启用剪贴板" })
    ).toBeVisible();
    expect(screen.queryByRole("heading", { name: "剪贴板历史" })).toBeNull();
    expect(
      screen.getByText("关闭后停止记录，释放运行资源，保留已有记录。")
    ).toBeVisible();
    expect(
      screen.getByText("自定义快捷键、卡片外观、记录规则和存储策略。")
    ).toBeVisible();
    expect(clipboard).toHaveAttribute("aria-current", "page");
    click("剪贴板设置");
    expect(openClipboardSettings).toHaveBeenCalledTimes(1);
  });

  it("外观只有跟随系统、浅色、深色，默认跟随系统", async () => {
    open("general");
    const themes = within(await screen.findByRole("group", { name: "外观" }));
    expect(themes.getAllByRole("button")).toHaveLength(3);
    expect(themes.getAllByRole("button")[0]).toHaveAttribute(
      "aria-pressed",
      "true"
    );
  });

  it("旧版的深色主题会换成新的深色", async () => {
    localStorage.setItem("agentgate_theme", "slate");
    open("general");
    const themes = within(await screen.findByRole("group", { name: "外观" }));
    expect(themes.getAllByRole("button")[2]).toHaveAttribute(
      "aria-pressed",
      "true"
    );
    expect(localStorage.getItem("agentgate_theme")).toBe("dark");
  });

  it("开机启动以系统里的实际状态为准", async () => {
    vi.mocked(enable).mockResolvedValue(undefined);
    open("general");
    const toggle = await screen.findByRole("switch", {
      name: "开机时打开 MuxLayer",
    });
    await waitFor(() => expect(toggle).toBeEnabled());
    fireEvent.click(toggle);
    await waitFor(() => expect(isEnabled).toHaveBeenCalledTimes(2));
    expect(enable).toHaveBeenCalled();
    expect(disable).not.toHaveBeenCalled();
    // 系统没有真的打开，开关就不能显示成打开。
    expect(toggle).toHaveAttribute("aria-checked", "false");
  });

  it("休眠：显示状态和等待时间，两个开关各自保存", async () => {
    open("general");
    expect(await screen.findByText(/正在阻止休眠，有 2 个请求/)).toBeVisible();
    expect(screen.getByLabelText("请求结束后再等")).toHaveValue("900");
    await clickSwitch("只在有请求时阻止");
    await waitFor(() =>
      expect(api.updateGatewaySettings).toHaveBeenLastCalledWith({
        wake_request_control: false,
      })
    );
    await clickSwitch("阻止自动休眠");
    await waitFor(() =>
      expect(api.updateGatewaySettings).toHaveBeenLastCalledWith({
        wake_enabled: false,
      })
    );
  });

  it("系统不支持阻止休眠时不给开关", async () => {
    vi.mocked(api.getWakeStatus).mockResolvedValue(
      wake({ supported: false, mode: "unsupported" })
    );
    open("general");
    expect(await screen.findByText(/只支持 macOS 和 Windows/)).toBeVisible();
    expect(screen.queryByRole("switch", { name: "阻止自动休眠" })).toBeNull();
  });

  it("没能阻止休眠时显示真实原因", async () => {
    vi.mocked(api.getWakeStatus).mockResolvedValue(
      wake({ mode: "error", active: false, last_error: "boom" })
    );
    open("general");
    expect(await screen.findByText(/没能阻止休眠：boom/)).toBeVisible();
  });
});

describe("休眠状态刷新", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());
  const advance = (ms: number) =>
    act(async () => void (await vi.advanceTimersByTimeAsync(ms)));

  it("停在通用页时每 5 秒刷新一次", async () => {
    open("general");
    await advance(0);
    vi.mocked(api.getWakeStatus).mockClear();
    await advance(4999);
    expect(api.getWakeStatus).not.toHaveBeenCalled();
    await advance(1);
    expect(api.getWakeStatus).toHaveBeenCalledTimes(1);
  });

  it("在别的分区不刷新，切回来马上刷新", async () => {
    const { router } = open("security");
    await advance(15000);
    expect(api.getWakeStatus).not.toHaveBeenCalled();
    await act(async () => void (await router.navigate("/settings/general")));
    await advance(0);
    expect(api.getWakeStatus).toHaveBeenCalledTimes(1);
  });
});

describe("网络与安全", () => {
  it("只显示打码的令牌，重置前说明哪些工具会断", async () => {
    vi.mocked(api.regenerateLocalAccessToken).mockResolvedValue({
      token_path: "/tmp/token",
      masked_token: "ag_****9999",
    } as never);
    open("security");
    expect(await screen.findByText("ag_****1234")).toBeVisible();
    click("重置…");
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText(/会连不上.*Codex。/)).toBeVisible();
    expect(api.regenerateLocalAccessToken).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "重置" }));
    expect(await screen.findByText("ag_****9999")).toBeVisible();
  });

  it("重置后还在用旧令牌的工具会列出来", async () => {
    useClients.setState({ value: [client("Codex", "stale_token")] });
    open("security");
    expect(await screen.findByText(/Codex 还在用旧的令牌/)).toBeVisible();
  });

  it("打开代理但没填地址，说明还没生效", async () => {
    open("security");
    await clickSwitch("通过代理访问供应商");
    await waitFor(() =>
      expect(api.updateGatewaySettings).toHaveBeenCalledWith({
        outbound_proxy_enabled: true,
      })
    );
    expect(
      (await screen.findAllByText(/填好代理地址才会生效/)).length
    ).toBeGreaterThan(0);
    expect(api.restartGateway).not.toHaveBeenCalled();
  });

  it("代理地址不合格不保存，合格后保存并重启网关", async () => {
    stored = gatewaySettings({ outbound_proxy_enabled: true });
    vi.mocked(api.restartGateway).mockResolvedValue(gatewayStatus());
    const { getByLabelText } = open("security");
    const input = await screen.findByLabelText("代理地址");
    fireEvent.change(input, { target: { value: "127.0.0.1:7890" } });
    click("保存");
    expect(screen.getByRole("alert")).toHaveTextContent("http://");
    expect(api.updateGatewaySettings).not.toHaveBeenCalled();
    await act(async () => {});
    fireEvent.change(getByLabelText("代理地址"), {
      target: { value: "http://127.0.0.1:7890" },
    });
    click("保存");
    await waitFor(() =>
      expect(api.updateGatewaySettings).toHaveBeenCalledWith({
        outbound_proxy_url: "http://127.0.0.1:7890",
      })
    );
  });
});

describe("数据与日志", () => {
  const importFile = (content: object) =>
    fireEvent.change(screen.getByLabelText("选文件…", { selector: "input" }), {
      target: { files: [new File([JSON.stringify(content)], "a.json")] },
    });

  it("导出默认不带 API Key，打开后提醒风险", async () => {
    open("data");
    fireEvent.click(await screen.findByRole("button", { name: "导出" }));
    await waitFor(() =>
      expect(api.exportConfigJson).toHaveBeenCalledWith(false)
    );
    expect(await screen.findByText(/\/tmp\/Downloads\/a.json/)).toBeVisible();
    await clickSwitch("包含 API Key");
    expect(screen.getByText(/明文 API Key/)).toBeVisible();
  });

  it("导出没写成文件时不说成功", async () => {
    vi.mocked(api.saveExportFile).mockRejectedValue({ message: "磁盘满了" });
    open("data");
    fireEvent.click(await screen.findByRole("button", { name: "导出" }));
    expect(await screen.findByText("磁盘满了")).toBeVisible();
  });

  it("导入前说明会替换全部、会丢 Key", async () => {
    vi.mocked(api.importConfigJson).mockResolvedValue({
      providers_imported: 1,
      route_profiles_imported: 0,
      secrets_applied: false,
    } as never);
    open("data");
    await screen.findByRole("button", { name: "导出" });
    importFile({ version: 1, providers: [{}], route_profiles: [] });
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText(/会被删除，不能撤销/)).toBeVisible();
    expect(within(dialog).getByText(/备份里没有 API Key/)).toBeVisible();
    expect(api.importConfigJson).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "删除并导入" }));
    expect(await screen.findByText(/去供应商页填 API Key/)).toBeVisible();
  });

  it("缩短保留天数要确认，延长直接保存", async () => {
    open("data");
    const days = await screen.findByLabelText("保留多久");
    fireEvent.change(days, { target: { value: "7" } });
    const dialog = screen.getByRole("dialog");
    expect(api.updateGatewaySettings).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));
    expect(days).toHaveValue("30");
    fireEvent.change(days, { target: { value: "90" } });
    await waitFor(() =>
      expect(api.updateGatewaySettings).toHaveBeenCalledWith({
        log_retention_days: 90,
      })
    );
  });

  it("清空请求记录要确认", async () => {
    vi.mocked(api.clearRequestLogs).mockResolvedValue(0 as never);
    open("data");
    fireEvent.click(await screen.findByRole("button", { name: "清空…" }));
    expect(api.clearRequestLogs).not.toHaveBeenCalled();
    click("清空");
    await waitFor(() => expect(api.clearRequestLogs).toHaveBeenCalled());
  });
});

describe("设置分区", () => {
  it("检查更新：有新版先确认再装", async () => {
    const downloadAndInstall = vi.fn().mockResolvedValue(undefined);
    vi.mocked(check).mockResolvedValue({
      version: "2.0.0",
      downloadAndInstall,
    } as never);
    open("about");
    fireEvent.click(await screen.findByRole("button", { name: "检查更新" }));
    expect(await screen.findByText("有新版本 2.0.0")).toBeVisible();
    click("更新并重启");
    expect(downloadAndInstall).not.toHaveBeenCalled();
    fireEvent.click(
      within(screen.getByRole("dialog")).getByRole("button", {
        name: "更新并重启",
      })
    );
    await waitFor(() => expect(downloadAndInstall).toHaveBeenCalled());
  });

  it("不认识的分区回到通用", async () => {
    const { router } = open("nope");
    await waitFor(() =>
      expect(router.state.location.pathname).toBe("/settings/general")
    );
  });

  it("连续保存按顺序执行，先发的不会盖掉后发的", async () => {
    const order: string[] = [];
    vi.mocked(api.updateGatewaySettings).mockImplementation(async (patch) => {
      const key = Object.keys(patch)[0];
      order.push(`start ${key}`);
      await new Promise((done) => setTimeout(done, key === "port" ? 20 : 0));
      order.push(`end ${key}`);
      stored = { ...stored, ...patch } as GatewaySettings;
      return stored;
    });
    await Promise.all([
      saveSettings({ port: 1 }),
      saveSettings({ auto_start: false }),
    ]);
    expect(order).toEqual([
      "start port",
      "end port",
      "start auto_start",
      "end auto_start",
    ]);
  });
});
