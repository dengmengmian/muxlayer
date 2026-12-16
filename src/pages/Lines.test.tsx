import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "@/lib/api";
import { I18nProvider } from "@/lib/i18n";
import { useClients } from "@/store/clients";
import { useGatewayStatus } from "@/store/global";
import { useLines } from "@/store/lines";
import type {
  ClientRegistryEntry,
  ClientStatus,
  LineStatus,
  ProviderView,
  RequestStats,
} from "@/lib/bindings";
import { LinesPage } from "./Lines";
import { active, line, member } from "./lines/fixtures";
import { request } from "./requests/fixtures";

vi.mock("@/lib/api");

const codex = {
  id: "codex",
  display_name: "Codex",
  description: "",
  icon: "codex",
  protocol: "openai_responses",
  connect_support: "supported",
  config_files: [
    { name: "config.toml", path: "/h/.codex/config.toml", exists: true },
  ],
  install: { state: "installed", program_path: null },
  supports_mcp: true,
} satisfies ClientRegistryEntry;
const connected = {
  client: "codex",
  display_name: "Codex",
  state: "connected",
  install: codex.install,
  is_config_written: true,
  matches_current_gateway: true,
  differences: [],
  base_url: "http://127.0.0.1:9090/v1",
  read_failure: null,
  last_changed_at: null,
  last_success: { state: "never_observed" },
} satisfies ClientStatus;

function setup(lines: LineStatus[], client: Partial<ClientStatus> = {}) {
  vi.mocked(api.getLineOverview).mockResolvedValue({
    lines,
    budget: "normal",
    unassigned_active: [],
  });
  vi.mocked(api.listClients).mockResolvedValue([codex]);
  vi.mocked(api.getClientStatuses).mockResolvedValue([
    { ...connected, ...client },
  ]);
}

async function open(path = "/") {
  localStorage.setItem("agentgate_locale", "zh");
  const router = createMemoryRouter([{ path: "*", element: <LinesPage /> }], {
    initialEntries: [path],
  });
  await act(async () => {
    render(
      <I18nProvider>
        <RouterProvider router={router} />
      </I18nProvider>
    );
  });
  return router;
}

describe("线路首页", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    useLines.setState({ value: null, error: null });
    useClients.setState({ value: null, error: null });
    useGatewayStatus.setState({
      value: { running: true } as api.GatewayStatus,
    });
    vi.mocked(api.listProviders).mockResolvedValue([]);
    vi.mocked(api.getRequestStats).mockRejectedValue({ message: "x" });
    vi.mocked(api.getBudgetStatus).mockRejectedValue({ message: "x" });
    vi.mocked(api.aggregateRouteProfileStats).mockResolvedValue([]);
    vi.mocked(api.getRouteTemplateRollback).mockResolvedValue(null);
    vi.mocked(api.detectClientRunning).mockResolvedValue([]);
    vi.mocked(api.listClientApplyHistory).mockResolvedValue([]);
    vi.mocked(api.codexDesktopAvailable).mockResolvedValue(false);
  });

  it("首选是 A 但 B 在应答时，只标 B 正在应答", async () => {
    setup([line([member("a"), member("b")], { active: [active("b")] })]);
    await open();
    const region = await screen.findByRole("region", {
      name: "Responses 线路",
    });
    expect(within(region).getByText("正在应答 · B")).toBeInTheDocument();
    expect(within(region).queryByText("正在应答 · A")).toBeNull();
  });

  it("线路接不了请求时，行里直接说是哪条", async () => {
    setup([
      line([member("a", { state: "missing_credential" })], { expected: null }),
    ]);
    await open();
    const region = await screen.findByRole("region", {
      name: "Responses 线路",
    });
    expect(
      within(region).getByText("Responses 现在接不了请求")
    ).toBeInTheDocument();
    expect(within(region).getByText("缺密钥")).toBeInTheDocument();
  });

  it("线路没断时不报警，只标出没有工具接入", async () => {
    setup([line([member("a")])], {
      state: "not_connected",
    });
    vi.mocked(api.listProviders).mockResolvedValue([
      { id: "a", availability: "verified" } as ProviderView,
    ]);
    await open();
    const region = await screen.findByRole("region", {
      name: "Responses 线路",
    });
    expect(within(region).getByText(/没有工具接入/)).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "开始设置" })).toBeNull();
  });

  it("读取失败显示原因和重试，不显示成没有线路", async () => {
    setup([]);
    vi.mocked(api.getLineOverview).mockRejectedValue({ message: "库打不开" });
    await open();
    expect(await screen.findByText(/库打不开/)).toBeInTheDocument();
    expect(screen.queryByText("还没有线路")).toBeNull();
  });

  it("改首选先预览，确认后带着读到的版本执行", async () => {
    setup([line([member("a"), member("b")])]);
    vi.mocked(api.previewRoutePrimaryChange).mockResolvedValue([
      {
        profile_id: "p1",
        version: "v9",
        from_provider_name: "A",
        to_provider_name: "B",
        to_availability: "unverified",
        clears_conditions: false,
      } as Awaited<ReturnType<typeof api.previewRoutePrimaryChange>>[number],
    ]);
    await open();
    fireEvent.click(
      await screen.findByRole("button", { name: "打开 Responses 线路设置" })
    );
    fireEvent.click(await screen.findByRole("button", { name: "B 的操作" }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "设为首选" }));
    await screen.findByText(/会影响：Codex/);
    const dialogs = screen.getAllByRole("dialog");
    const dialog = dialogs[dialogs.length - 1];
    expect(dialog).toHaveTextContent("会影响：Codex");
    expect(dialog).toHaveTextContent("B 还没有验证过能不能用");
    expect(api.applyRoutePrimaryChange).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "设为首选" }));
    await waitFor(() =>
      expect(api.applyRoutePrimaryChange).toHaveBeenCalledWith("b", [
        { profile_id: "p1", version: "v9" },
      ])
    );
  });

  it("地址过期的工具标出来，更新配置前先看改动，带指纹写入", async () => {
    setup([line([member("a")])], {
      state: "stale_address",
      matches_current_gateway: false,
      differences: [
        {
          field: "base_url",
          file: "config.toml",
          key: "base_url",
          actual: "http://127.0.0.1:8080/v1",
          expected: "http://127.0.0.1:9090/v1",
        },
      ],
    });
    vi.mocked(api.previewClientChange).mockResolvedValue({
      client_id: "codex",
      files: [
        {
          name: "config.toml",
          path: "/h/.codex/config.toml",
          operation: "modify",
          replaces_whole_file: false,
          keys: [
            {
              key: "base_url",
              kind: "changed",
              before: "旧地址",
              after: "新地址",
              is_secret: false,
            },
          ],
        },
      ],
      warnings: [],
      has_changes: true,
      fingerprint: "f1",
    });
    vi.mocked(api.executeClientChange).mockResolvedValue({
      client_id: "codex",
      has_changes: true,
      undo_history_id: "h1",
      files: [],
      warnings: [],
    });
    await open("/?client=codex");
    expect(
      await screen.findByText("Codex 连不上，要更新配置")
    ).toBeInTheDocument();
    expect(await screen.findAllByText("地址过期")).not.toHaveLength(0);
    fireEvent.click(await screen.findByRole("button", { name: "更新配置…" }));
    const dialog = await screen.findByRole("dialog");
    await within(dialog).findByText(/旧地址/);
    expect(api.executeClientChange).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "写入" }));
    await waitFor(() =>
      expect(api.executeClientChange).toHaveBeenCalledWith(
        expect.objectContaining({ kind: "connect", client: "codex" }),
        "f1"
      )
    );
  });

  it("结束进程先确认，逐个结束列出的进程", async () => {
    setup([line([member("a")])]);
    vi.mocked(api.detectClientRunning).mockResolvedValue([
      { pid: 11, command: "codex" },
      { pid: 12, command: "codex" },
    ]);
    await open("/?client=codex");
    fireEvent.click(await screen.findByRole("button", { name: "结束进程…" }));
    const dialog = await screen.findByRole("dialog", {
      name: "结束 Codex 的 2 个进程？",
    });
    expect(api.killClientProcess).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "结束进程" }));
    await waitFor(() =>
      expect(vi.mocked(api.killClientProcess).mock.calls).toEqual([
        ["codex", 11],
        ["codex", 12],
      ])
    );
  });

  it("没装 Codex 桌面版时不显示重启按钮", async () => {
    setup([line([member("a")])]);
    await open("/?client=codex");
    await screen.findByRole("button", { name: "测试链路" });
    expect(
      screen.queryByRole("button", { name: "重启 Codex 桌面版" })
    ).toBeNull();
  });

  it("切回窗口时重新读取工具的配置", async () => {
    setup([line([member("a")])]);
    await open();
    const before = vi.mocked(api.getClientStatuses).mock.calls.length;
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(api.getClientStatuses).toHaveBeenCalledTimes(before + 1);
  });

  it("新建方案和改名都带上正确的线路和版本", async () => {
    setup([line([member("a")])]);
    vi.mocked(api.createRouteProfile).mockResolvedValue({
      id: "p9",
    } as Awaited<ReturnType<typeof api.createRouteProfile>>);
    await open("/?line=openai_responses");
    fireEvent.click(await screen.findByRole("button", { name: "新建方案…" }));
    fireEvent.change(screen.getByLabelText("名称"), {
      target: { value: "省钱" },
    });
    fireEvent.click(screen.getByRole("button", { name: "新建" }));
    await waitFor(() =>
      expect(api.createRouteProfile).toHaveBeenCalledWith({
        name: "省钱",
        input_protocol: "openai_responses",
      })
    );
    fireEvent.click(
      await screen.findByRole("button", { name: "方案「默认」的操作" })
    );
    fireEvent.click(await screen.findByRole("menuitem", { name: "重命名…" }));
    fireEvent.change(screen.getByLabelText("名称"), {
      target: { value: "日常" },
    });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() =>
      expect(api.updateRouteProfile).toHaveBeenCalledWith(
        "p1",
        { name: "日常" },
        "v1"
      )
    );
  });

  it("移除首选前说明谁会接手", async () => {
    setup([line([member("a"), member("b")])]);
    await open();
    fireEvent.click(
      await screen.findByRole("button", { name: "打开 Responses 线路设置" })
    );
    fireEvent.click(await screen.findByRole("button", { name: "A 的操作" }));
    fireEvent.click(
      await screen.findByRole("menuitem", { name: "从这条线路移除" })
    );
    await screen.findByText(/B 会接手/);
    const dialogs = screen.getAllByRole("dialog");
    const dialog = dialogs[dialogs.length - 1];
    expect(dialog).toHaveTextContent("B 会接手");
    fireEvent.click(
      within(dialog).getByRole("button", { name: "从这条线路移除" })
    );
    await waitFor(() =>
      expect(api.removeProviderFromRoute).toHaveBeenCalledWith("p1", "a", "v1")
    );
  });

  // 全新安装自带一个没填密钥的 DeepSeek，供应商数量不是 0。
  it("供应商都没有密钥、也没接工具时，首页带去首次引导", async () => {
    setup([line([member("a", { state: "missing_credential" })])], {
      state: "not_connected",
    });
    useGatewayStatus.setState({
      value: { running: false } as api.GatewayStatus,
    });
    vi.mocked(api.listProviders).mockResolvedValue([
      { id: "a", availability: "missing_credentials" } as ProviderView,
    ]);
    const router = await open();
    expect(
      await screen.findByRole("heading", { name: "还没有能用的供应商" })
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "开始设置" }));
    expect(router.state.location.pathname).toBe("/setup");
  });

  it("供应商列表读不出来时，不说成没有供应商", async () => {
    setup([line([member("a")])], { state: "not_connected" });
    vi.mocked(api.listProviders).mockRejectedValue({ message: "x" });
    await open();
    await screen.findByRole("region", { name: "Responses 线路" });
    expect(screen.queryByRole("button", { name: "开始设置" })).toBeNull();
  });

  it("花费只算经网关花掉的钱，没有价格的次数单独说", async () => {
    setup([line([member("a")])]);
    vi.mocked(api.getRequestStats).mockResolvedValue({
      today_total: 5,
      today_errors: 0,
      today_cost: 99,
    } as RequestStats);
    vi.mocked(api.getBudgetStatus).mockResolvedValue({
      spent_today: 1.5,
      unpriced_today: 2,
      limit: null,
      strategy: "notify_only",
    });
    const router = await open();
    expect(await screen.findByText("花费 $1.50")).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "另有 2 次算不出花费，没算进去" })
    );
    expect(router.state.location.pathname).toBe("/usage");
  });

  it("预算拦下新请求时，说明新请求会被拦下", async () => {
    setup([line([member("a")])]);
    vi.mocked(api.getLineOverview).mockResolvedValue({
      lines: [line([member("a")])],
      budget: "blocking",
      unassigned_active: [],
    });
    await open();
    expect(
      await screen.findByText("今天的花费已到上限，新请求会被拦下。")
    ).toBeInTheDocument();
  });

  it("首页显示最近请求，点一条去请求记录", async () => {
    setup([line([member("a")])]);
    vi.mocked(api.listRequests).mockResolvedValue({
      items: [
        request("r1", {
          timestamp: new Date().toISOString(),
          client: "Codex",
          provider: "A",
          model: "model-r1",
        }),
      ],
      total: 1,
    });
    const router = await open();
    expect(await screen.findByText("最近请求")).toBeInTheDocument();
    const cell = await screen.findByText("model-r1");
    fireEvent.click(cell.closest("tr")!);
    expect(router.state.location.pathname).toBe("/requests");
    expect(router.state.location.search).toContain("request=r1");
  });

  it("同一协议有两个工具时各有一路，静止时不画请求光点", async () => {
    setup([line([member("a")])]);
    vi.mocked(api.listClients).mockResolvedValue([
      codex,
      { ...codex, id: "gemini", display_name: "Other" },
    ]);
    vi.mocked(api.getClientStatuses).mockResolvedValue([
      connected,
      { ...connected, client: "gemini" },
    ]);
    await open();
    const graph = await screen.findByRole("group", { name: "线路汇流图" });
    expect(graph.querySelectorAll("svg path[data-client]")).toHaveLength(2);
    expect(graph.querySelector("animateMotion")).toBeNull();
    expect(within(graph).getByText("Other")).toBeVisible();
  });
  it("悬停或聚焦只描亮当前线路，不产生请求光点，停网时保留虚线", async () => {
    setup([line([member("a")])]);
    await open();
    const graph = await screen.findByRole("group", { name: "线路汇流图" });
    const row = graph.querySelector(".route-row")!;
    const wire = graph.querySelector("path[data-client]")!;
    const trace = () => graph.querySelector(".route-trace");
    expect(trace()).toBeNull();
    fireEvent.mouseEnter(row);
    expect(trace()).toHaveAttribute("d", wire.getAttribute("d"));
    expect(graph.querySelector(".route-pulse")).toBeNull();
    fireEvent.mouseLeave(row);
    expect(trace()).toBeNull();
    fireEvent.focus(row.querySelector("button")!);
    expect(trace()).toBeInTheDocument();
    act(() =>
      useGatewayStatus.setState({
        value: { running: false } as api.GatewayStatus,
      })
    );
    expect(trace()).toBeNull();
    expect(wire).toHaveAttribute("stroke-dasharray", "3 4");
  });

  it("并发请求各自经过中枢，快速完成后仍能走完，刷新不会重播", async () => {
    const path = line([member("a")]);
    setup([path]);
    await open();
    const graph = await screen.findByRole("group", { name: "线路汇流图" });
    const update = (patch: Partial<LineStatus>) =>
      act(async () => {
        useLines.setState({
          value: {
            lines: [{ ...path, ...patch }],
            budget: "normal",
            unassigned_active: [],
          },
        });
      });
    const pulses = () => graph.querySelectorAll(".route-pulse");
    const first = active("a");
    const second = active("a", { request_id: "r2" });
    await update({ active: [first, second] });
    expect(pulses()).toHaveLength(2);
    const dot = pulses()[0];
    const last_answer = request("r2", { timestamp: new Date().toISOString() });
    await update({ last_answer });
    expect(pulses()).toHaveLength(2);
    expect(pulses()[0]).toBe(dot);
    // jsdom 缺少 AnimationEvent 时，React 监听 WebKit 前缀事件。
    const end =
      "AnimationEvent" in window ? "animationend" : "webkitAnimationEnd";
    pulses().forEach((pulse) =>
      fireEvent(pulse, new Event(end, { bubbles: true }))
    );
    await update({ last_answer });
    expect(pulses()).toHaveLength(0);
  });

  it("仅在收到新应答时补画错过的短请求，停网时清除动效", async () => {
    const path = line([member("a")], { last_answer: request("old") });
    setup([path]);
    await open();
    const graph = await screen.findByRole("group", { name: "线路汇流图" });
    expect(graph.querySelector(".route-pulse")).toBeNull();
    await act(async () => {
      const last_answer = request("quick", {
        client: "codex_exec/0.178",
        timestamp: new Date().toISOString(),
      });
      useLines.setState({
        value: {
          lines: [{ ...path, last_answer }],
          budget: "normal",
          unassigned_active: [],
        },
      });
    });
    expect(graph.querySelector(".route-pulse")).toBeInTheDocument();
    act(() =>
      useGatewayStatus.setState({
        value: { running: false } as api.GatewayStatus,
      })
    );
    expect(graph.querySelector(".route-pulse")).toBeNull();
  });

  it("匿名 Chat 请求只经过已确认的中枢到模型段，不算到 CodeLeveler 名下", async () => {
    const chat = line(
      [member("a")],
      {
        active: [
          active("a", { client: "Generic", route: "/v1/chat/completions" }),
        ],
      },
      { input_protocol: "openai_chat_completions" }
    );
    setup([chat]);
    vi.mocked(api.listClients).mockResolvedValue([
      {
        ...codex,
        id: "codeleveler",
        display_name: "CodeLeveler",
        protocol: "openai_chat_completions",
      },
    ]);
    vi.mocked(api.getClientStatuses).mockResolvedValue([
      { ...connected, client: "codeleveler" },
    ]);
    await open();
    const graph = await screen.findByRole("group", { name: "线路汇流图" });
    expect(within(graph).getByText("CodeLeveler")).toBeVisible();
    expect(graph.querySelector(".route-pulse path")?.getAttribute("d")).toMatch(
      /^M 120 /
    );
    expect(within(graph).queryByText("正在应答 · A")).toBeNull();
  });

  it("系统要求减少动态效果时，保留应答文字并停用光点", async () => {
    vi.stubGlobal("matchMedia", () => ({
      matches: true,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    }));
    try {
      setup([line([member("a")], { active: [active("a")] })]);
      await open();
      const graph = await screen.findByRole("group", { name: "线路汇流图" });
      expect(within(graph).getByText("正在应答 · A")).toBeVisible();
      fireEvent.mouseEnter(graph.querySelector(".route-row")!);
      expect(graph.querySelector(".route-trace")).toBeNull();
      expect(graph.querySelector(".route-pulse")).toBeNull();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("仅用今天完整的网关记录计算中位延迟和切换数", async () => {
    setup([line([member("a")])]);
    const timestamp = new Date().toISOString();
    vi.mocked(api.listRequests).mockResolvedValue({
      total: 3,
      items: [
        request("a", { timestamp, latency_ms: 200 }),
        request("b", {
          timestamp,
          latency_ms: 400,
          outcome: "succeeded_after_switch",
        }),
        request("c", { timestamp, latency_ms: null }),
      ],
    });
    await open();
    expect(
      await screen.findByRole("region", { name: "今日转发请求" })
    ).toHaveTextContent("中位延迟300 ms");
    expect(screen.getByText("切换次数").parentElement).toHaveTextContent("1");
    expect(api.listRequests).toHaveBeenCalledWith(
      expect.objectContaining({ source: "gateway", from: expect.any(String) })
    );
  });

  it("固定模式不把闲置和条件分流的供应商当作自动备用", async () => {
    setup([
      line(
        [member("a"), member("b"), member("c", { routing_conditions: "{}" })],
        {},
        { mode: "manual" }
      ),
    ]);
    await open();
    const row = await screen.findByRole("region", { name: "Responses 线路" });
    expect(within(row).queryByText("B · C")).toBeNull();
    expect(within(row).getByText("条件分流")).toBeVisible();
  });
  it("有预计模型但缺少凭证时，线路仍展示故障", async () => {
    setup([line([member("a", { state: "missing_credential" })])]);
    await open();
    const row = await screen.findByRole("region", { name: "Responses 线路" });
    expect(within(row).getByText("缺密钥")).toBeVisible();
    expect(document.querySelector("path[data-client]")).toHaveAttribute(
      "stroke-dasharray",
      "3 4"
    );
  });
  it("统计页被截断时不显示样本中位数，按独立查询计切换和失败总数", async () => {
    setup([line([member("a")])]);
    vi.mocked(api.listRequests).mockImplementation(async (q) => ({
      items: [request("r1")],
      total:
        q.outcome === "failed"
          ? 31
          : q.outcome === "succeeded_after_switch"
            ? 11
            : 501,
    }));
    await open();
    const region = await screen.findByRole("region", { name: "今日转发请求" });
    expect(region).not.toHaveTextContent("中位延迟");
    expect(region).toHaveTextContent("切换次数11");
    expect(region).toHaveTextContent("31 次失败");
  });
});
