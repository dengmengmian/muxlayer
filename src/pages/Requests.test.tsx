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
import { networkApi } from "@/lib/networkApi";
import { I18nProvider } from "@/lib/i18n";
import { useClients } from "@/store/clients";
import { __resetGlobalStoresForTest, useGatewayStatus } from "@/store/global";
import { useLines } from "@/store/lines";
import type {
  CostBreakdown,
  RequestPage,
  RequestStats,
  RequestSummary,
} from "@/lib/bindings";
import { Requests } from "./Requests";
import { line } from "./lines/fixtures";
import { attempt, logDetail, request, trace } from "./requests/fixtures";
import { aiView } from "./network/testFixtures";

vi.mock("@/lib/networkApi", () => ({ networkApi: { aiView: vi.fn() } }));
vi.mock("@/lib/api");
vi.mock("@tauri-apps/api/app", () => ({ getVersion: async () => "9.9.9" }));

const stats: RequestStats = {
  total: 10,
  success: 9,
  errors: 1,
  success_rate: 90,
  avg_latency_ms: 800,
  today_total: 3,
  today_errors: 1,
  total_input_tokens: 5000,
  total_output_tokens: 500,
  today_input_tokens: 100,
  today_output_tokens: 10,
  total_cost: 12,
  today_cost: 1,
  total_cache_write_tokens: 0,
  total_cache_read_tokens: 0,
  today_cache_write_tokens: 0,
  today_cache_read_tokens: 300,
  today_codex_compact: 2,
  daily: [],
  providers: [],
};

const usageRow = (patch: Partial<CostBreakdown>): CostBreakdown => ({
  key: "A",
  provider: "A",
  request_count: 4,
  input_tokens: 10,
  output_tokens: 5,
  cache_read_tokens: 0,
  cache_write_tokens: 0,
  cost: 1.5,
  unpriced_count: 0,
  has_price: true,
  ...patch,
});

const pageOf = (
  items: RequestSummary[],
  total = items.length
): RequestPage => ({
  items,
  total,
});

function setup(page: RequestPage = pageOf([request("r1"), request("r2")])) {
  vi.mocked(api.listRequests).mockResolvedValue(page);
  vi.mocked(api.listProviders).mockResolvedValue([]);
  vi.mocked(api.listRouteProfiles).mockResolvedValue([line([]).profile]);
  vi.mocked(api.listClients).mockResolvedValue([
    { id: "codex", display_name: "Codex CLI" },
  ] as never);
  vi.mocked(api.getClientStatuses).mockResolvedValue([
    { client: "codex", state: "connected" },
  ] as never);
  vi.mocked(api.getBudgetStatus).mockResolvedValue({
    spent_today: 1.25,
    unpriced_today: 0,
    limit: 5,
    strategy: "block",
  });
  vi.mocked(api.getRequestTrace).mockImplementation(async (id) =>
    trace(request(id))
  );
  vi.mocked(api.getRequestLogDetail).mockImplementation(async (id) =>
    logDetail(id)
  );
  vi.mocked(api.getRequestStatsRange).mockResolvedValue(stats);
  vi.mocked(api.aggregateCostByProvider).mockResolvedValue([usageRow({})]);
}

async function open(path = "/requests") {
  localStorage.setItem("agentgate_locale", "zh");
  const router = createMemoryRouter(
    [
      { path: "/requests", element: <Requests /> },
      { path: "*", element: <p>别的页面</p> },
    ],
    { initialEntries: [path] }
  );
  await act(async () => {
    render(
      <I18nProvider>
        <RouterProvider router={router} />
      </I18nProvider>
    );
  });
  return router;
}

const click = async (name: string | RegExp, role = "button") =>
  act(async () => {
    fireEvent.click(screen.getByRole(role, { name }));
  });
const choose = async (label: string | RegExp, value: string) =>
  act(async () => {
    fireEvent.change(screen.getByLabelText(label), { target: { value } });
  });
/// 后端推来「有请求开始或结束」时，线路概况会换成新对象。
const pushActivity = () =>
  act(async () => {
    useLines.setState({
      value: { lines: [], budget: "normal", unassigned_active: [] },
    });
  });
const rowModels = () =>
  within(screen.getByRole("table", { name: "请求列表" }))
    .getAllByText(/^model-/)
    .map((node) => node.textContent);
const detailPanel = () => screen.getByRole("region", { name: "请求详情" });
/// 结果、供应商等细条件收在「更多筛选」里；有条件时它本来就会展开。
const chooseMore = async (label: string, value: string) => {
  if (!screen.queryByLabelText(label)) await click("更多筛选");
  await choose(label, value);
};

describe("请求页", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(networkApi.aiView).mockResolvedValue(
      aiView({ correlations: [] })
    );
    __resetGlobalStoresForTest();
    useLines.setState({ value: null, error: null });
    useClients.setState({ value: null, error: null });
    useGatewayStatus.setState({
      value: {
        running: true,
        host: "127.0.0.1",
        port: 4141,
        active_provider: null,
        input_protocol: "",
        output_protocol: "",
        started_at: null,
      },
    });
    Object.assign(navigator, {
      clipboard: { writeText: vi.fn().mockResolvedValue(undefined) },
    });
  });

  it("网络路径只显示本请求的候选连接，并能进入连接详情", async () => {
    setup();
    const link = aiView().correlations[0];
    vi.mocked(networkApi.aiView).mockResolvedValue(
      aiView({ correlations: [{ ...link, request_id: "r1" }] })
    );
    await open("/requests?request=r1");
    expect(await screen.findByText("网络路径")).toBeVisible();
    expect(screen.getByText(/域名和时间相符/)).toBeVisible();
    expect(screen.getByText(/命中规则/)).toBeVisible();
    expect(screen.getByText(/网络出口/)).toBeVisible();
    expect(screen.getByText(/DOMAIN api.example.com/)).toHaveTextContent(
      "Tokyo"
    );
    expect(
      screen.getByRole("link", { name: /#9 api.example.com:443/ })
    ).toHaveAttribute("href", "/network/connections?connection=9");
  });

  it("执行中的请求完成后自动显示网络路径", async () => {
    setup();
    const entry = { ...aiView().correlations[0], request_id: "r1" };
    vi.mocked(networkApi.aiView)
      .mockResolvedValueOnce(aiView({ in_flight: [entry], correlations: [] }))
      .mockResolvedValue(aiView({ correlations: [entry] }));
    await open("/requests?request=r1");
    expect(await screen.findByText("正在执行")).toBeVisible();
    expect(
      await screen.findByText(/DOMAIN api.example.com/, {}, { timeout: 3000 })
    ).toHaveTextContent("Tokyo");
  });

  it("网络路径缺少记录时不借用其他请求的线路", async () => {
    setup();
    vi.mocked(networkApi.aiView).mockResolvedValue(aiView());
    await open("/requests?request=r1");
    expect(await screen.findByText("暂无此请求的网络记录")).toBeVisible();
    expect(screen.queryByText(/Tokyo/)).toBeNull();
  });

  it("网络路径按请求发生时的开关标记未匹配请求", async () => {
    setup();
    const sample = aiView().correlations[0];
    vi.mocked(networkApi.aiView).mockResolvedValue(
      aiView({
        enabled: true,
        correlations: [
          {
            ...sample,
            request_id: "r1",
            routing_enabled: false,
            connections: [],
          },
        ],
      })
    );
    await open("/requests?request=r1");
    expect(await screen.findByText("跟随系统")).toBeVisible();
    expect(screen.queryByText(/Tokyo/)).toBeNull();
  });

  it("线路页带来的条件都生效，工具编号换成记录里的名字，只查一次", async () => {
    setup();
    await open(
      "/requests?line=p1&client=codex&range=today&outcome=failed&source=gateway"
    );
    expect(api.listRequests).toHaveBeenCalledTimes(1);
    expect(api.listRequests).toHaveBeenCalledWith(
      expect.objectContaining({
        route_profile_id: "p1",
        client: "Codex CLI",
        outcome: "failed",
        source: "gateway",
        from: expect.any(String),
      })
    );
    expect(screen.getByLabelText("工具")).toHaveValue("codex");
  });

  it("结果、供应商切换和失败原因直接写在列表里，缺的显示横线", async () => {
    setup(
      pageOf([
        request("r1", {
          outcome: "succeeded_after_switch",
          abandoned_providers: ["B"],
        }),
        request("r2", { outcome: "failed", failure_kind: "rate_limited" }),
        request("r3", {
          outcome: "unknown",
          client: null,
          provider: null,
          input_tokens: null,
          output_tokens: null,
          latency_ms: null,
          cost: null,
        }),
        request("r4", { outcome: "blocked", provider: null }),
      ])
    );
    await open();
    const table = screen.getByRole("table", { name: "请求列表" });
    expect(within(table).getByText("B → A")).toBeInTheDocument();
    expect(within(table).getByText("限流")).toBeInTheDocument();
    expect(within(table).getAllByText("—").length).toBeGreaterThanOrEqual(4);
    expect(within(table).getByText("没发给供应商")).toBeInTheDocument();
  });

  it("读取失败说失败并能重试，不当成没有记录", async () => {
    setup();
    vi.mocked(api.listRequests).mockRejectedValueOnce({
      code: "X",
      message: "打不开",
    });
    await open();
    expect(screen.getByText("打不开")).toBeInTheDocument();
    expect(screen.queryByText("还没有请求")).toBeNull();
    await click("重试");
    expect(rowModels()).toEqual(["model-r1", "model-r2"]);
  });

  it("没有记录时给出已接入工具的试用命令；筛不到时能清空筛选", async () => {
    setup(pageOf([]));
    const router = await open("/requests?outcome=failed");
    expect(screen.getByText("没有符合条件的请求")).toBeInTheDocument();
    await act(async () => {
      fireEvent.click(screen.getAllByRole("button", { name: "清空筛选" })[0]);
    });
    expect(router.state.location.search).toBe("");
    await click("复制命令 codex");
    expect(navigator.clipboard.writeText).toHaveBeenCalledWith("codex");
  });

  it("慢返回的旧请求结果不覆盖新请求", async () => {
    setup();
    const resolvers: ((page: RequestPage) => void)[] = [];
    vi.mocked(api.listRequests).mockImplementation(
      () => new Promise((resolve) => resolvers.push(resolve))
    );
    await open();
    await chooseMore("结果", "failed");
    expect(resolvers).toHaveLength(2);
    await act(async () => resolvers[1](pageOf([request("new")])));
    await act(async () => resolvers[0](pageOf([request("old")])));
    expect(rowModels()).toEqual(["model-new"]);
  });

  it("翻页回到顶部；在第 2 页换筛选只查一次第一页", async () => {
    setup(pageOf([request("r1")], 250));
    const router = await open();
    const scroller = screen.getByTestId("request-scroll");
    scroller.scrollTo = vi.fn() as never;
    await click("下一页");
    expect(api.listRequests).toHaveBeenLastCalledWith(
      expect.objectContaining({ offset: 100 })
    );
    expect(scroller.scrollTo).toHaveBeenCalledWith({ top: 0 });
    vi.mocked(api.listRequests).mockClear();
    await chooseMore("结果", "failed");
    expect(api.listRequests).toHaveBeenCalledTimes(1);
    expect(api.listRequests).toHaveBeenCalledWith(
      expect.objectContaining({ offset: 0, outcome: "failed" })
    );
    expect(router.state.location.search).toBe("?outcome=failed");
  });

  it("搜索停手后才查，并写进网址", async () => {
    setup();
    const router = await open();
    await click("更多筛选");
    await choose(/搜索模型、客户端、编号/, "abc");
    expect(api.listRequests).toHaveBeenCalledTimes(1);
    await waitFor(() =>
      expect(api.listRequests).toHaveBeenLastCalledWith(
        expect.objectContaining({ keyword: "abc" })
      )
    );
    expect(router.state.location.search).toBe("?q=abc");
  });

  describe("来了新请求", () => {
    const next = pageOf([
      request("r3"),
      request("r1", { model: "model-r1-done" }),
      request("r2"),
    ]);

    it("停在顶部、没开详情时直接出现", async () => {
      setup();
      await open();
      vi.mocked(api.listRequests).mockResolvedValue(next);
      await pushActivity();
      expect(rowModels()).toEqual(["model-r3", "model-r1-done", "model-r2"]);
    });

    it("正在往下看时不插入，只提示条数，点了才显示", async () => {
      setup();
      await open();
      screen.getByTestId("request-scroll").scrollTop = 300;
      vi.mocked(api.listRequests).mockResolvedValue(next);
      await pushActivity();
      expect(rowModels()).toEqual(["model-r1-done", "model-r2"]);
      await click("有 1 条新请求");
      expect(rowModels()).toEqual(["model-r3", "model-r1-done", "model-r2"]);
    });

    it("开着详情时列表不动，选中项还在", async () => {
      setup();
      const router = await open("/requests?request=r2");
      vi.mocked(api.listRequests).mockResolvedValue(next);
      await pushActivity();
      expect(rowModels()).toEqual(["model-r1-done", "model-r2"]);
      expect(router.state.location.search).toBe("?request=r2");
      expect(detailPanel()).toHaveTextContent("成功");
    });

    it("刷新失败时留着旧内容并说明", async () => {
      setup();
      await open();
      vi.mocked(api.listRequests).mockRejectedValue({
        code: "X",
        message: "忙",
      });
      await pushActivity();
      expect(rowModels()).toEqual(["model-r1", "model-r2"]);
      expect(screen.getByText(/刚才的刷新失败.*忙/)).toBeInTheDocument();
    });
  });

  it("详情：完整尝试链、额外调用、用量、计价依据和选路原因", async () => {
    setup();
    vi.mocked(api.getRequestTrace).mockResolvedValue(
      trace(
        request("r1", {
          outcome: "succeeded_after_switch",
          abandoned_providers: ["B"],
        }),
        {
          attempts: [
            attempt("l1", {
              provider: "B",
              failure_kind: "server",
              status_code: 503,
              error_message: "overloaded",
              cost: null,
            }),
            attempt("l2", {
              cost_basis: JSON.stringify({
                source: "builtin",
                price_provider: "deepseek",
                model_pattern: "m",
                unit: "usd_per_1m_tokens",
                input_price: 0.28,
                output_price: 1.12,
                cache_read_price: null,
                cache_write_price: null,
                request_price: null,
                effective_from: null,
                retroactive: true,
              }),
            }),
          ],
          internal_calls: [
            {
              log_id: "l3",
              provider: "A",
              model: "small",
              status_code: 200,
              latency_ms: 10,
              input_tokens: 1,
              output_tokens: 1,
              cost: 0.001,
              error_message: null,
            },
          ],
        }
      )
    );
    vi.mocked(api.getRequestLogDetail).mockResolvedValue(
      logDetail("l2", {
        trace_json: JSON.stringify({
          route_decision: {
            profile_name: "默认",
            mode: "failover",
            selected_provider_name: "A",
            candidates: [
              { provider_name: "A", skip_reasons: [] },
              { provider_name: "C", skip_reasons: ["cooldown"] },
            ],
          },
        }),
      })
    );
    await open("/requests?request=r1");
    const detail = detailPanel();
    expect(detail).toHaveTextContent("B 没成功，自动换到 A 完成");
    expect(detail).toHaveTextContent("尝试过程（2 次）");
    expect(detail).toHaveTextContent("上游故障");
    expect(detail).toHaveTextContent("overloaded");
    expect(detail).toHaveTextContent("额外调用（1 次）");
    expect(detail).toHaveTextContent("输入 $0.28、输出 $1.12");
    expect(detail).toHaveTextContent("后来补算");
    await waitFor(() =>
      expect(detail).toHaveTextContent("方案「默认」，失败自动切换")
    );
    expect(detail).toHaveTextContent("冷却中");
    // 供应商没报告缓存，不能说命中 0%。
    expect(detail).not.toHaveTextContent("0%");
  });

  it("点一行打开详情；按次看原始内容并复制", async () => {
    setup();
    vi.mocked(api.getRequestLogDetail).mockImplementation(async (id) =>
      logDetail(id, {
        raw_request: '{"from":"tool"}',
        converted_request: '{"to":"provider"}',
      })
    );
    const router = await open();
    await act(async () => {
      fireEvent.click(screen.getByText("model-r1"));
    });
    expect(router.state.location.search).toBe("?request=r1");
    await click("看第 1 次的内容");
    const dialog = screen.getByRole("dialog");
    expect(dialog).toHaveTextContent('"from": "tool"');
    expect(dialog).not.toHaveTextContent("provider");
    await click("并排");
    expect(dialog).toHaveTextContent('"to": "provider"');
    fireEvent.click(within(dialog).getAllByRole("button", { name: "复制" })[0]);
    expect(navigator.clipboard.writeText).toHaveBeenCalledWith(
      '{"from":"tool"}'
    );
  });

  it("复制 cURL 和排查资料；没留下内容的不能复制 cURL", async () => {
    setup();
    vi.mocked(api.getRequestLogDetail).mockImplementation(async (id) =>
      logDetail(id, { raw_request: '{"a":1}' })
    );
    await open("/requests?request=r1");
    const detail = detailPanel();
    const openMenu = async () => {
      await act(async () => {
        fireEvent.click(within(detail).getByRole("button", { name: "更多" }));
      });
      await waitFor(() =>
        expect(
          screen.getByRole("menuitem", { name: /复制为 cURL/ })
        ).toBeEnabled()
      );
    };
    await openMenu();
    await click(/复制为 cURL/, "menuitem");
    expect(navigator.clipboard.writeText).toHaveBeenLastCalledWith(
      expect.stringContaining("http://127.0.0.1:4141/v1/responses")
    );
    await openMenu();
    await click("复制排查资料，不含对话", "menuitem");
    const text = vi.mocked(navigator.clipboard.writeText).mock.lastCall![0];
    expect(JSON.parse(text)).toMatchObject({
      app_version: "9.9.9",
      attempts: [{ provider: "A" }],
    });
    expect(text).not.toContain("raw_request");
  });

  it("补录的记录说明没有网关内容，但保留用量和会话", async () => {
    setup();
    vi.mocked(api.getRequestTrace).mockResolvedValue(
      trace(
        request("r1", {
          outcome: "imported",
          source: "claude_session",
          session_id: "sess-1",
        })
      )
    );
    await open("/requests?request=r1");
    const detail = detailPanel();
    expect(detail).toHaveTextContent("没有网关路由或请求体");
    expect(detail).not.toHaveTextContent("尝试过程");
    expect(detail).toHaveTextContent("所属会话");
    expect(
      within(detail).getByRole("button", { name: "看对话" })
    ).toBeInTheDocument();
    expect(api.getRequestLogDetail).not.toHaveBeenCalled();
  });

  it("详情在请求行下方打开，标签页能看转换对比和响应", async () => {
    setup();
    vi.mocked(api.getRequestLogDetail).mockResolvedValue(
      logDetail("log-r1", {
        raw_request: '{"from":"tool"}',
        converted_request: '{"to":"provider"}',
        raw_response: '{"answer":1}',
        converted_response: '{"answer":2}',
      })
    );
    await open("/requests?request=r1");
    const detail = detailPanel();
    expect(
      within(detail).getByRole("tab", { name: "路由追踪" })
    ).toHaveAttribute("aria-selected", "true");
    expect(screen.getByRole("table", { name: "请求列表" })).toBeInTheDocument();

    await click("转换对比", "tab");
    await waitFor(() => expect(detail).toHaveTextContent('"from": "tool"'));
    expect(detail).toHaveTextContent('"to": "provider"');

    await click("响应", "tab");
    await waitFor(() => expect(detail).toHaveTextContent('"answer": 2'));
    expect(detail).toHaveTextContent("HTTP 200");
  });

  it("失败详情底部能检查路径、修复后验证和自检", async () => {
    setup();
    vi.mocked(api.getRequestTrace).mockResolvedValue(
      trace(
        request("r1", {
          outcome: "failed",
          failure_kind: "rate_limited",
          status_code: 429,
          error_message: "rate_limit_exceeded",
        })
      )
    );
    const router = await open("/requests?request=r1");
    const detail = detailPanel();
    expect(
      within(detail).getByRole("button", { name: "检查路径" })
    ).toBeInTheDocument();
    expect(
      within(detail).getByRole("button", { name: "自检" })
    ).toBeInTheDocument();

    await act(async () => {
      fireEvent.click(
        within(detail).getByRole("button", { name: "修复后验证" })
      );
    });
    const dialog = screen.getByRole("dialog");
    expect(dialog).toHaveTextContent("不会自动重放用户内容");
    expect(dialog).toHaveTextContent('"request_id": "r1"');
    await act(async () => {
      fireEvent.click(
        within(dialog).getAllByRole("button", { name: "关闭" }).slice(-1)[0]
      );
    });

    await act(async () => {
      fireEvent.click(within(detail).getByRole("button", { name: "检查路径" }));
    });
    expect(router.state.location.pathname).toBe("/");
    expect(router.state.location.search).toBe("?line=openai_responses");
  });

  it("只看失败和来源筛选都写进网址，再点一次能取消", async () => {
    setup();
    const router = await open();
    await click("只看失败");
    expect(router.state.location.search).toBe("?outcome=failed");
    expect(api.listRequests).toHaveBeenLastCalledWith(
      expect.objectContaining({ outcome: "failed", offset: 0 })
    );

    await click("更多筛选");
    await click("全部来源");
    await click("经过网关", "menuitem");
    expect(router.state.location.search).toBe("?outcome=failed&source=gateway");
    expect(api.listRequests).toHaveBeenLastCalledWith(
      expect.objectContaining({ outcome: "failed", source: "gateway" })
    );

    await click("只看失败");
    expect(router.state.location.search).toBe("?source=gateway");
    expect(api.listRequests).toHaveBeenLastCalledWith(
      expect.objectContaining({ outcome: null, source: "gateway" })
    );
  });

  it("换筛选时收起不属于新条件的详情", async () => {
    setup();
    const router = await open("/requests?request=r1");
    expect(detailPanel()).toBeInTheDocument();
    await click("更多筛选");
    await click("全部来源");
    await click("经过网关", "menuitem");
    expect(router.state.location.search).toBe("?source=gateway");
    expect(
      screen.queryByRole("region", { name: "请求详情" })
    ).not.toBeInTheDocument();
  });

  it("按会话切到聚合视图，再切回逐条请求", async () => {
    setup();
    vi.mocked(api.aggregateRequestLogsBySession).mockResolvedValue([]);
    const router = await open();
    await click("按会话");
    expect(router.state.location.search).toBe("?view=usage&by=session");
    expect(api.aggregateRequestLogsBySession).toHaveBeenCalled();

    await click("逐条请求");
    expect(router.state.location.search).toBe("");
    expect(api.listRequests).toHaveBeenLastCalledWith(
      expect.objectContaining({ offset: 0 })
    );
  });

  it("链接里的请求已不存在时说清楚，列表照常", async () => {
    setup();
    vi.mocked(api.getRequestTrace).mockRejectedValue({
      code: "NOT_FOUND",
      message: "没有这个请求",
    });
    await open("/requests?request=gone");
    expect(screen.getByText("没有这个请求")).toBeInTheDocument();
    expect(rowModels()).toHaveLength(2);
  });

  it("预算剩余一直可见，超了说明后果，没设就给入口", async () => {
    setup();
    const router = await open();
    expect(screen.getByText("预算还剩 $3.75（共 $5.00）")).toBeInTheDocument();
    vi.mocked(api.getBudgetStatus).mockResolvedValue({
      spent_today: 6,
      unpriced_today: 0,
      limit: 5,
      strategy: "block",
    });
    await pushActivity();
    expect(screen.getByText(/新请求会被拦下/)).toBeInTheDocument();
    await click("预算设置", "link");
    expect(router.state.location.pathname).toBe("/settings/gateway");
  });

  it("没有价格的请求单独说出来，不让花费看起来是全部", async () => {
    setup();
    vi.mocked(api.getBudgetStatus).mockResolvedValue({
      spent_today: 0,
      unpriced_today: 3,
      limit: null,
      strategy: "notify_only",
    });
    await open();
    expect(
      screen.getByText("另有 3 次算不出花费，没算进去")
    ).toBeInTheDocument();
  });

  it("花费没读到就说没读到，不显示 $0", async () => {
    setup();
    vi.mocked(api.getBudgetStatus).mockRejectedValue({
      code: "X",
      message: "锁住了",
    });
    await open();
    expect(screen.getByText("花费没读到：锁住了")).toBeInTheDocument();
    expect(screen.queryByText(/今天经网关花了/)).toBeNull();
  });

  it("补录日志并刷新；清空要先确认", async () => {
    setup();
    vi.mocked(api.syncCodexSessions).mockResolvedValue({
      files_scanned: 3,
      imported: 5,
      skipped: 1,
      errors: ["坏文件"],
    });
    await open();
    await click("更多");
    await click("补录 Codex 的用量", "menuitem");
    expect(screen.getByText(/补录 5 条/)).toBeInTheDocument();
    expect(screen.getByText("1 个文件没读成")).toBeInTheDocument();
    expect(api.listRequests).toHaveBeenCalledTimes(2);
    await click("更多");
    await click("清空全部记录…", "menuitem");
    expect(api.clearRequestLogs).not.toHaveBeenCalled();
    await click("清空");
    expect(api.clearRequestLogs).toHaveBeenCalled();
    expect(api.listRequests).toHaveBeenCalledTimes(3);
  });

  it("失败时告诉他下一步怎么办", async () => {
    setup();
    vi.mocked(api.getRequestTrace).mockResolvedValue(
      trace(request("r2", { outcome: "failed", failure_kind: "quota" }))
    );
    await open("/requests?request=r2");
    expect(await screen.findByText(/去供应商的网站充值/)).toBeInTheDocument();
  });

  describe("用量", () => {
    it("按供应商汇总，缺价的不显示成 $0，点名字看明细", async () => {
      setup();
      vi.mocked(api.aggregateCostByProvider).mockResolvedValue([
        usageRow({ key: "A", unpriced_count: 1 }),
        usageRow({ key: "B", cost: 0, unpriced_count: 4 }),
      ]);
      const router = await open("/requests?view=usage");
      expect(api.listRequests).not.toHaveBeenCalled();
      expect(api.aggregateCostByProvider).toHaveBeenCalledWith(7, 100);
      expect(screen.getByText("1 次没算")).toBeInTheDocument();
      expect(screen.getByText("没有价格")).toBeInTheDocument();
      // 今天：读缓存 300 / (300 + 输入 100)。
      expect(screen.getByText("75%")).toBeInTheDocument();
      await click("B");
      expect(router.state.location.search).toBe("?provider=B");
    });

    it("缺价的能直接去补；花费是 0 也看得到每天的请求和失败", async () => {
      setup();
      vi.mocked(api.listProviders).mockResolvedValue([
        { id: "p-b", name: "B" },
      ] as never);
      vi.mocked(api.aggregateCostByProvider).mockResolvedValue([
        usageRow({ key: "B", cost: 0, unpriced_count: 4 }),
      ]);
      const day = {
        success: 7,
        input_tokens: 0,
        output_tokens: 0,
        cost: 0,
        cache_write_tokens: 0,
        cache_read_tokens: 0,
      };
      vi.mocked(api.getRequestStatsRange).mockResolvedValue({
        ...stats,
        daily: [
          { ...day, date: "2026-04-01", total: 7, errors: 0 },
          { ...day, date: "2026-04-02", total: 10, errors: 3 },
        ],
      });
      const router = await open("/requests?view=usage");
      expect(
        screen.getByText(
          "最多的是 2026-04-02，10 次请求。这段时间共失败 3 次。"
        )
      ).toBeInTheDocument();
      await click("去补 B 的价格");
      expect(router.state.location.pathname).toBe("/providers");
      expect(router.state.location.search).toBe("?id=p-b");
    });

    it("按工具看时，跳明细用工具编号", async () => {
      setup();
      vi.mocked(api.aggregateCostByClient).mockResolvedValue([
        usageRow({ key: "Codex CLI" }),
      ]);
      const router = await open("/requests?view=usage&by=client&days=30");
      expect(api.aggregateCostByClient).toHaveBeenCalledWith(30, 100);
      await click("Codex CLI");
      expect(router.state.location.search).toBe("?client=codex");
    });

    it("按会话看：能读对话、看请求，删除要先确认", async () => {
      setup();
      vi.mocked(api.aggregateRequestLogsBySession).mockResolvedValue([
        {
          session_id: "sess-1",
          source: "codex_session",
          provider: "A",
          providers: ["A"],
          model: "m",
          first_seen: "2026-12-15T00:00:00Z",
          last_seen: "2026-12-15T01:00:00Z",
          request_count: 4,
          input_tokens: 10,
          output_tokens: 5,
          cache_read_tokens: 0,
          cache_write_tokens: 0,
          cost: 0.2,
          unpriced_count: 0,
        },
      ]);
      vi.mocked(api.getSessionConversation).mockResolvedValue([
        { role: "user", text: "你好", timestamp: null },
        { role: "assistant", text: "[Tool: Bash]", timestamp: null },
      ]);
      vi.mocked(api.sessionResumeCommand).mockResolvedValue(
        "codex resume sess-1"
      );
      const router = await open(
        "/requests?view=usage&by=session&source=imported"
      );
      expect(api.aggregateRequestLogsBySession).toHaveBeenCalledWith(
        expect.objectContaining({ source: "session_log" }),
        100
      );
      await click("sess-1");
      expect(screen.getByText("你好")).toBeInTheDocument();
      expect(screen.getByText(/用了工具 Bash/)).toBeInTheDocument();
      expect(api.sessionResumeCommand).toHaveBeenCalledWith(
        "sess-1",
        expect.any(String)
      );
      await click("复制继续对话的命令");
      expect(navigator.clipboard.writeText).toHaveBeenCalledWith(
        "codex resume sess-1"
      );
      await act(async () => {
        fireEvent.click(
          screen.getAllByRole("button", { name: "关闭" }).slice(-1)[0]
        );
      });
      await click("会话 sess-1 的操作");
      await click("删除会话…", "menuitem");
      expect(api.deleteSession).not.toHaveBeenCalled();
      await click("删除");
      expect(api.deleteSession).toHaveBeenCalledWith("sess-1");
      await click("会话 sess-1 的操作");
      await click("看它的全部请求", "menuitem");
      expect(router.state.location.search).toBe("?session=sess-1");
    });

    it("读取失败说失败，不显示成没有用量", async () => {
      setup();
      vi.mocked(api.aggregateCostByProvider).mockRejectedValue({
        code: "X",
        message: "读不了",
      });
      await open("/requests?view=usage");
      expect(screen.getByText("读不了")).toBeInTheDocument();
      expect(screen.queryByText("这段时间没有用量")).toBeNull();
    });
  });

  it("分段只改结果条件，选中项就地展开，活动更新保留详情和滚动", async () => {
    setup();
    const router = await open("/requests?provider=A");
    await click("切换过");
    expect(api.listRequests).toHaveBeenLastCalledWith(
      expect.objectContaining({
        outcome: "succeeded_after_switch",
        provider: "A",
      })
    );
    await click("全部");
    expect(router.state.location.search).toBe("?provider=A");
    const row = screen.getByText("model-r1").closest("tr")!;
    fireEvent.click(row);
    await waitFor(() =>
      expect(row.nextElementSibling).toContainElement(detailPanel())
    );
    const scroll = screen.getByTestId("request-scroll");
    scroll.scrollTop = 120;
    await pushActivity();
    expect(scroll.scrollTop).toBe(120);
    expect(row.nextElementSibling).toContainElement(detailPanel());
    fireEvent.click(row);
    await waitFor(() =>
      expect(screen.queryByRole("region", { name: "请求详情" })).toBeNull()
    );
  });

  it("输入后马上收起筛选也要提交关键字", async () => {
    setup();
    const router = await open();
    await click("更多筛选");
    await choose(/搜索模型/, "codex");
    await click("收起筛选");
    await waitFor(() =>
      expect(router.state.location.search).toContain("q=codex")
    );
  });
  it("列表读取失败仍能独立显示深链详情", async () => {
    setup();
    vi.mocked(api.listRequests).mockRejectedValue({ message: "加载失败" });
    await open("/requests?request=r1");
    expect(detailPanel()).toBeVisible();
  });
});
