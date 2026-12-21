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
import { GatewayConfirm } from "@/components/layout/GatewayConfirm";
import type { GatewaySettings } from "@/lib/bindings";
import { useClients } from "@/store/clients";
import { __resetGlobalStoresForTest, useGatewayStatus } from "@/store/global";
import { useGatewayControl } from "@/store/gatewayControl";
import { useLines } from "@/store/lines";
import { Gateway } from "./Gateway";
import {
  client,
  gatewaySettings,
  gatewayStatus,
} from "./settings/testFixtures";

vi.mock("@/lib/api");

let stored: GatewaySettings;

async function open(over: Partial<GatewaySettings> = {}) {
  stored = gatewaySettings(over);
  const view = renderPage(
    <>
      <Gateway />
      <GatewayConfirm />
    </>,
    { path: "/settings/gateway" }
  );
  await screen.findByRole("region", { name: "监听与请求" });
  return view;
}
const click = (name: string) =>
  fireEvent.click(screen.getByRole("button", { name }));
const commit = (label: string, value: string) => {
  const input = screen.getByLabelText(label);
  fireEvent.change(input, { target: { value } });
  fireEvent.blur(input);
};

describe("Gateway settings", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    __resetGlobalStoresForTest();
    useGatewayControl.setState({
      pending: null,
      startError: null,
      confirming: null,
    });
    useLines.setState({
      value: { lines: [], budget: "normal", unassigned_active: [] } as never,
    });
    useClients.setState({
      value: [client("Codex", "connected"), client("Kimi", "not_connected")],
      error: null,
      refresh: vi.fn().mockResolvedValue(undefined),
    });
    vi.mocked(api.getGatewayStatus).mockResolvedValue(gatewayStatus());
    vi.mocked(api.getGatewaySettings).mockImplementation(async () => stored);
    vi.mocked(api.updateGatewaySettings).mockImplementation(async (patch) => {
      stored = { ...stored, ...patch } as GatewaySettings;
      return stored;
    });
    vi.mocked(api.startGateway).mockResolvedValue(gatewayStatus());
    vi.mocked(api.restartGateway).mockImplementation(async () =>
      gatewayStatus({ port: stored.port })
    );
    vi.mocked(api.stopGateway).mockResolvedValue(
      gatewayStatus({ running: false })
    );
  });

  it("停止要确认，启动和空闲时的重启直接执行", async () => {
    await open();
    fireEvent.click(await screen.findByRole("button", { name: "停止" }));
    expect(api.stopGateway).not.toHaveBeenCalled();
    const dialog = screen.getByRole("dialog", { name: "停止网关？" });
    fireEvent.click(within(dialog).getByRole("button", { name: "停止" }));
    fireEvent.click(await screen.findByRole("button", { name: "启动" }));
    await waitFor(() => expect(api.startGateway).toHaveBeenCalled());
    fireEvent.click(await screen.findByRole("button", { name: "重启" }));
    await waitFor(() => expect(api.restartGateway).toHaveBeenCalled());
  });

  it("停止失败时确认框不关，并显示原因", async () => {
    vi.mocked(api.stopGateway).mockRejectedValue({ message: "停不下来" });
    await open();
    fireEvent.click(await screen.findByRole("button", { name: "停止" }));
    const dialog = screen.getByRole("dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "停止" }));
    expect(await within(dialog).findByText("停不下来")).toBeVisible();
  });

  it("改端口前说明哪些工具会断，确认后保存并重启", async () => {
    await open();
    await screen.findByText("模型网关运行中");
    fireEvent.change(screen.getByLabelText("端口"), {
      target: { value: "8080" },
    });
    click("保存…");
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText(/会连不上.*Codex。/)).toBeVisible();
    expect(within(dialog).queryByText(/Kimi/)).toBeNull();
    expect(api.updateGatewaySettings).not.toHaveBeenCalled();
    fireEvent.click(
      within(dialog).getByRole("button", { name: "保存并重启网关" })
    );
    await waitFor(() => expect(api.restartGateway).toHaveBeenCalled());
    expect(api.updateGatewaySettings).toHaveBeenCalledWith({
      host: "127.0.0.1",
      port: 8080,
    });
  });

  it("改完后指出配置已过期的工具，带去首页更新", async () => {
    const { router } = await open();
    act(() =>
      useClients.setState({ value: [client("Codex", "stale_address")] })
    );
    expect(screen.getByText(/Codex 还在用旧的地址/)).toBeVisible();
    click("去更新");
    await waitFor(() =>
      expect(router.state.location.search).toBe(
        `?client=${client("Codex", "stale_address").entry.id}`
      )
    );
  });

  it("不止一个过期时，带去首页看全部", async () => {
    const { router } = await open();
    act(() =>
      useClients.setState({
        value: [
          client("Codex", "stale_address"),
          client("Kimi", "stale_address"),
        ],
      })
    );
    click("去更新");
    await waitFor(() =>
      expect(router.state.location.search).toBe("?clients=1")
    );
  });

  it("保存成功但重启失败时，不说成没保存", async () => {
    vi.mocked(api.restartGateway).mockRejectedValue({ message: "端口被占用" });
    await open();
    await screen.findByText("模型网关运行中");
    fireEvent.change(screen.getByLabelText("端口"), {
      target: { value: "8080" },
    });
    click("保存…");
    click("保存并重启网关");
    expect(
      await screen.findByText(/已保存，但网关没启动起来：端口被占用/)
    ).toBeVisible();
  });

  it("端口不合格不能保存；没保存就离开要确认", async () => {
    const { router } = await open();
    const port = screen.getByLabelText("端口");
    fireEvent.change(port, { target: { value: "70000" } });
    expect(screen.getByText(/1 到 65535/)).toBeVisible();
    expect(screen.getByRole("button", { name: "保存…" })).toBeDisabled();
    await act(async () => void router.navigate("/elsewhere"));
    expect(screen.getByText("放弃没保存的修改？")).toBeVisible();
  });

  it("开放给局域网时提醒别人能用额度", async () => {
    await open();
    click("同一网络的设备");
    click("保存…");
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText(/都能用你的供应商额度/)).toBeVisible();
    expect(within(dialog).queryByText(/会连不上/)).toBeNull();
  });

  it("运行中的地址和设置不一致时提示重启", async () => {
    await open({ port: 9191 });
    expect(await screen.findByText(/新地址还没生效/)).toBeVisible();
    click("重启生效");
    await waitFor(() =>
      expect(useGatewayStatus.getState().value?.port).toBe(9191)
    );
  });

  it("打开自动启动、开启花费提醒各自保存", async () => {
    await open();
    fireEvent.click(
      screen.getByRole("switch", { name: "打开 MuxLayer 时启动网关" })
    );
    await waitFor(() =>
      expect(api.updateGatewaySettings).toHaveBeenCalledWith({
        auto_start: false,
      })
    );
    expect(screen.queryByLabelText("到这个金额提醒")).toBeNull();
    fireEvent.click(screen.getByRole("switch", { name: "今日花费提醒" }));
    expect(await screen.findByLabelText("到这个金额提醒")).toBeVisible();
    expect(screen.getByText(/只统计经过网关的花费/)).toBeVisible();
  });

  it("花费金额为 0、乱填、没变都不保存，合格才保存", async () => {
    await open({ cost_alert_enabled: true, cost_alert_threshold: 5 });
    for (const value of ["0", "abc", "5"]) commit("到这个金额提醒", value);
    expect(api.updateGatewaySettings).not.toHaveBeenCalled();
    commit("到这个金额提醒", "20");
    await waitFor(() =>
      expect(api.updateGatewaySettings).toHaveBeenCalledWith({
        cost_alert_threshold: 20,
      })
    );
  });

  it("请求大小只接受 1 到 128", async () => {
    await open();
    for (const value of ["0", "abc", "32", "4096"]) {
      commit("单个请求最大", value);
    }
    expect(screen.getByText(/1 到 128/)).toBeVisible();
    expect(api.updateGatewaySettings).not.toHaveBeenCalled();
    commit("单个请求最大", "64");
    await waitFor(() =>
      expect(api.updateGatewaySettings).toHaveBeenCalledWith({
        request_body_limit_mb: 64,
      })
    );
  });

  it("读不到设置时说明原因，不显示默认值", async () => {
    vi.mocked(api.getGatewaySettings).mockRejectedValue({ message: "坏了" });
    renderPage(<Gateway />, { path: "/settings/gateway" });
    expect(await screen.findByText("读不到设置")).toBeVisible();
    expect(screen.queryByLabelText("端口")).toBeNull();
  });
});
