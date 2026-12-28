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
import { __resetGlobalStoresForTest } from "@/store/global";
import { useLines } from "@/store/lines";
import type { ProviderView, RoutePrimaryChange } from "@/lib/bindings";
import { Providers } from "./Providers";
import { line, member } from "./lines/fixtures";
import { provider } from "./providers/fixtures";
import { profile, config } from "./network/testFixtures";
import { gatewaySettings } from "./settings/testFixtures";

vi.mock("@/lib/networkApi", () => ({
  networkApi: {
    getActiveProfile: vi.fn(),
    saveProfile: vi.fn(),
  },
}));
vi.mock("@/lib/api");

const first = provider("a");
const second = provider("b", {
  availability: "verification_failed",
  default_model: "other-model",
});

const testResult = {
  success: true,
  status: "connected",
  message: "",
  latency_ms: 300,
  supports_vision: null,
  error_code: null,
  keys: [],
  config_changed_during_test: false,
};

function setup(items: ProviderView[] = [first, second]) {
  vi.mocked(api.listProviders).mockResolvedValue(items);
  vi.mocked(api.getLineOverview).mockResolvedValue({
    lines: [line([member("a"), member("b")])],
    budget: "normal",
    unassigned_active: [],
  });
  vi.mocked(api.getEffectivePrices).mockResolvedValue([
    { model: "model-a", basis: null },
  ]);
  vi.mocked(api.getProviderHealth).mockResolvedValue({
    provider: "A",
    h1_total: 0,
    h1_success: 0,
    h1_success_rate: 0,
    h1_avg_latency_ms: 0,
    h1_p95_latency_ms: 0,
    h24_total: 0,
    h24_success: 0,
    h24_success_rate: 0,
    h24_avg_latency_ms: 0,
    recent_errors: [],
  });
  vi.mocked(api.aggregateProviderDetailStats).mockResolvedValue({
    provider: "A",
    latency_points: [],
    model_stats: [],
  });
  vi.mocked(api.listProviderRuntimeStatus).mockResolvedValue([]);
  vi.mocked(api.testProvider).mockResolvedValue(testResult);
}

async function open(path = "/providers") {
  localStorage.setItem("agentgate_locale", "zh");
  const router = createMemoryRouter(
    [
      { path: "/providers", element: <Providers /> },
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

const openTab = async (name: string) =>
  act(async () => {
    fireEvent.click(screen.getByRole("tab", { name }));
  });
const click = async (name: string | RegExp, role = "button") =>
  act(async () => {
    fireEvent.click(screen.getByRole(role, { name }));
  });
const type = (label: string, value: string) =>
  fireEvent.change(screen.getByLabelText(label), { target: { value } });
const edit = async () => click("编辑");

describe("供应商页", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    __resetGlobalStoresForTest();
    useLines.setState({ value: null, error: null });
  });

  it("网络出口按当前供应商域名保存并保留其他供应商和全局规则", async () => {
    setup([provider("a", { responses_base_url: "https://other.test/v1" })]);
    const current = profile();
    const other = {
      provider_id: "b",
      host: "other.example",
      target: { kind: "direct" as const },
    };
    current.ai_routing = { enabled: false, providers: [other], agents: [] };
    vi.mocked(api.getGatewaySettings).mockResolvedValue(gatewaySettings());
    vi.mocked(networkApi.getActiveProfile).mockResolvedValue(current);
    vi.mocked(networkApi.saveProfile).mockResolvedValue(config(current));
    await open();
    await click("设置网络出口");
    const dialog = screen.getByRole("dialog", { name: "网络出口" });
    expect(within(dialog).getByText(/当前仅保存设置/)).toBeVisible();
    fireEvent.click(
      within(dialog).getByRole("switch", {
        name: "启用 AI 网络路由（所有供应商）",
      })
    );
    expect(within(dialog).getAllByLabelText("api.example.com")).toHaveLength(1);
    fireEvent.change(within(dialog).getByLabelText("api.example.com"), {
      target: { value: "outbound:node_tokyo" },
    });
    fireEvent.change(within(dialog).getByLabelText("other.test"), {
      target: { value: "group:group_auto" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "保存" }));
    await waitFor(() =>
      expect(networkApi.saveProfile).toHaveBeenCalledWith({
        ...current,
        ai_routing: {
          enabled: true,
          agents: [],
          providers: [
            other,
            {
              provider_id: "a",
              host: "api.example.com",
              target: { kind: "outbound", id: "node_tokyo" },
            },
            {
              provider_id: "a",
              host: "other.test",
              target: { kind: "group", id: "group_auto" },
            },
          ],
        },
      })
    );
  });

  it("网络出口允许移除指定线路并恢复全局规则", async () => {
    setup([first]);
    const current = profile();
    current.ai_routing.providers = [
      { provider_id: "a", host: "api.example.com", target: { kind: "direct" } },
    ];
    vi.mocked(api.getGatewaySettings).mockResolvedValue(gatewaySettings());
    vi.mocked(networkApi.getActiveProfile).mockResolvedValue(current);
    vi.mocked(networkApi.saveProfile).mockResolvedValue(config(current));
    await open();
    await click("设置网络出口");
    const dialog = screen.getByRole("dialog", { name: "网络出口" });
    const select = within(dialog).getByLabelText("api.example.com");
    expect(select).toHaveValue("direct");
    fireEvent.change(select, { target: { value: "inherit" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "保存" }));
    await waitFor(() =>
      expect(networkApi.saveProfile).toHaveBeenCalledWith({
        ...current,
        ai_routing: { enabled: true, agents: [], providers: [] },
      })
    );
  });

  it("没有供应商时引导添加；读取失败时说失败，不当成没有", async () => {
    setup([]);
    await open();
    expect(screen.getByText("还没有供应商")).toBeInTheDocument();
    await click("添加供应商");
    expect(
      screen.getByRole("dialog", { name: "添加供应商" })
    ).toBeInTheDocument();
  });

  it("读取失败显示原因并能重试", async () => {
    setup();
    vi.mocked(api.listProviders).mockRejectedValueOnce({
      code: "DATABASE_ERROR",
      message: "打不开",
    });
    await open();
    expect(screen.getByText("打不开")).toBeInTheDocument();
    expect(screen.queryByText("还没有供应商")).toBeNull();
    await click("重试");
    expect(screen.getByRole("heading", { name: "A" })).toBeInTheDocument();
  });

  it("选中项来自网址，验证失败的不显示成可用，搜索能按模型找", async () => {
    setup();
    const router = await open("/providers?id=b");
    expect(screen.getByRole("heading", { name: "B" })).toBeInTheDocument();
    expect(screen.getAllByText("验证失败").length).toBeGreaterThan(0);
    expect(screen.queryByText("验证通过")).toBeNull();
    type("搜名称或模型", "other");
    expect(screen.queryByRole("button", { name: /^A/ })).toBeNull();
    type("搜名称或模型", "");
    await click(/^A/);
    expect(router.state.location.search).toBe("?id=a");
  });

  it("只保存改过的项，清空的项单独说明", async () => {
    setup();
    vi.mocked(api.updateProvider).mockResolvedValue({
      ...first,
      name: "新名字",
      reasoning_model: null,
    });
    await open("/providers?id=a");
    await edit();
    type("名称", "新名字");
    await openTab("管理模型");
    type("推理模型", "");
    await click("保存");
    expect(api.updateProvider).toHaveBeenCalledWith("a", {
      name: "新名字",
      clear_fields: ["reasoning_model"],
    });
    expect(screen.queryByText("有没保存的修改")).toBeNull();
    expect(screen.getByRole("heading", { name: "新名字" })).toBeInTheDocument();
    expect(screen.queryByLabelText("名称")).toBeNull();
  });

  it("编辑中再点一次回到只读", async () => {
    setup();
    await open("/providers?id=a");
    expect(screen.queryByLabelText("名称")).toBeNull();
    await edit();
    expect(screen.getByLabelText("名称")).toBeInTheDocument();
    await click("完成");
    expect(screen.queryByLabelText("名称")).toBeNull();
    expect(screen.getByRole("heading", { name: "A" })).toBeInTheDocument();
  });

  it("编辑中有修改时再点一次，先确认再放弃", async () => {
    setup();
    await open("/providers?id=a");
    await edit();
    type("名称", "新名字");
    await click("完成");
    expect(
      screen.getByRole("dialog", { name: "放弃没保存的修改？" })
    ).toBeInTheDocument();
    await click("放弃修改");
    expect(screen.queryByLabelText("名称")).toBeNull();
    expect(screen.getByRole("heading", { name: "A" })).toBeInTheDocument();
  });

  it("保存失败留住修改并说明原因", async () => {
    setup();
    vi.mocked(api.updateProvider).mockRejectedValue({
      code: "X",
      message: "写不进去",
    });
    await open("/providers?id=a");
    await edit();
    type("名称", "新名字");
    await click("保存");
    expect(screen.getByRole("alert")).toHaveTextContent("写不进去");
    expect(screen.getByLabelText("名称")).toHaveValue("新名字");
  });

  it("有没保存的修改时，切供应商和切页面都先问", async () => {
    setup();
    const router = await open("/providers?id=a");
    await edit();
    type("名称", "新名字");
    await click(/^B/);
    expect(
      screen.getByRole("dialog", { name: "放弃没保存的修改？" })
    ).toBeInTheDocument();
    await click("继续编辑");
    expect(router.state.location.search).toBe("?id=a");
    expect(screen.getByLabelText("名称")).toHaveValue("新名字");
    await act(async () => {
      await router.navigate("/requests");
    });
    await click("放弃修改");
    expect(router.state.location.pathname).toBe("/requests");
  });

  it("多把密钥按需读出来，能加能改；读失败不影响已保存的", async () => {
    setup();
    vi.mocked(api.getProviderKeys)
      .mockRejectedValueOnce({ code: "X", message: "读不了" })
      .mockResolvedValue(["k1", "k2"]);
    vi.mocked(api.updateProvider).mockResolvedValue(first);
    await open("/providers?id=a");
    await edit();
    expect(api.getProviderKeys).not.toHaveBeenCalled();
    await click("查看和修改");
    expect(screen.getByText(/读不了/)).toBeInTheDocument();
    await click("查看和修改");
    expect(screen.getByLabelText("第 2 把密钥")).toHaveValue("k2");
    await click("再加一把");
    type("第 3 把密钥", "k3");
    await click("保存");
    expect(api.updateProvider).toHaveBeenCalledWith("a", {
      api_key: '["k1","k2","k3"]',
    });
  });

  it("读模型列表只放进表单，不保存", async () => {
    setup();
    vi.mocked(api.previewProviderModels).mockResolvedValue([
      "model-a",
      "model-new",
    ]);
    vi.mocked(api.seedModelCapabilities).mockResolvedValue({
      "model-new": ["vision"],
    });
    await open("/providers?id=a");
    await edit();
    type("地址", "https://edited/v1");
    await openTab("管理模型");
    await click("拉取模型");
    expect(api.previewProviderModels).toHaveBeenCalledWith(
      expect.objectContaining({
        provider_id: "a",
        base_url: "https://edited/v1",
        api_key: null,
      })
    );
    const isChecked = (name: string) =>
      (screen.getByRole("checkbox", { name }) as HTMLInputElement).checked;
    expect(isChecked("model-new")).toBe(false);
    // 供应商没返回、但列表里原来有的，不会悄悄丢掉。
    expect(
      screen.getByRole("checkbox", { name: /model-b.*没返回/ })
    ).toBeChecked();
    await click("model-new", "checkbox");
    await click("用这 3 个");
    expect(screen.getByText("model-new")).toBeInTheDocument();
    expect(api.updateProvider).not.toHaveBeenCalled();
    expect(screen.getByText("有没保存的修改")).toBeInTheDocument();
  });

  it("测试失败按错误码说明，并逐把列出密钥结果", async () => {
    setup();
    vi.mocked(api.testProvider).mockResolvedValue({
      ...testResult,
      success: false,
      error_code: "some_keys_failed",
      message: "1/2",
      keys: [
        {
          index: 0,
          masked_key: "sk-1",
          success: true,
          status_code: 200,
          error_code: null,
          message: null,
          latency_ms: 10,
        },
        {
          index: 1,
          masked_key: "sk-2",
          success: false,
          status_code: 401,
          error_code: "invalid_api_key",
          message: null,
          latency_ms: 10,
        },
      ],
    });
    await open("/providers?id=a");
    await click("测试连接");
    expect(screen.getByText(/有的密钥不能用/)).toBeInTheDocument();
    expect(screen.getByText(/密钥被拒绝/)).toHaveTextContent("第 2 把密钥");
    expect(api.listProviders).toHaveBeenCalledTimes(2);
  });

  it("设首选默认一条都不选，冲突后重读并说明", async () => {
    setup();
    const change = (id: string): RoutePrimaryChange => ({
      profile_id: id,
      profile_name: id,
      input_protocol: "openai_responses",
      is_default: true,
      in_effect: true,
      mode: "failover",
      version: `v-${id}`,
      from_provider_id: "b",
      from_provider_name: "B",
      from_availability: "verified",
      to_provider_id: "a",
      to_provider_name: "A",
      to_availability: "verified",
      changed: true,
      joins_route: false,
      clears_conditions: false,
      blocked_code: null,
    });
    vi.mocked(api.previewRoutePrimaryChange).mockResolvedValue([
      change("p1"),
      change("p2"),
    ]);
    vi.mocked(api.applyRoutePrimaryChange).mockRejectedValueOnce({
      code: "ROUTE_PROFILE_VERSION_CONFLICT",
      message: "x",
    });
    await open("/providers?id=a");
    await click("设为首选…");
    const dialog = screen.getByRole("dialog");
    within(dialog)
      .getAllByRole("checkbox")
      .forEach((box) => expect(box).not.toBeChecked());
    expect(
      within(dialog).getByRole("button", { name: "修改 0 条线路" })
    ).toBeDisabled();
    fireEvent.click(within(dialog).getAllByRole("checkbox")[0]);
    await click("修改 1 条线路");
    expect(api.applyRoutePrimaryChange).toHaveBeenCalledWith("a", [
      { profile_id: "p1", version: "v-p1" },
    ]);
    expect(screen.getByText(/刚被别处改过/)).toBeInTheDocument();
    expect(api.previewRoutePrimaryChange).toHaveBeenCalledTimes(2);
  });

  const impact = {
    provider_id: "a",
    provider_name: "A",
    is_global_fallback: false,
    routes: [
      {
        profile_id: "p1",
        profile_name: "默认",
        input_protocol: "openai_responses",
        in_effect: true,
        version: "v1",
        is_primary: true,
        remaining_members: [{ provider_id: "b", provider_name: "B" }],
        becomes_empty: false,
        needs_replacement: true,
      },
    ],
  };

  it("删除前必须指定接替者", async () => {
    setup();
    vi.mocked(api.previewProviderDelete).mockResolvedValue(impact);
    vi.mocked(api.deleteProvider).mockResolvedValue(true);
    const router = await open("/providers?id=a");
    await click("删除供应商");
    expect(screen.getByRole("button", { name: "删除" })).toBeDisabled();
    fireEvent.change(screen.getByRole("combobox", { name: /的新首选/ }), {
      target: { value: "b" },
    });
    await click("删除");
    expect(api.deleteProvider).toHaveBeenCalledWith("a", [
      { profile_id: "p1", version: "v1", new_primary_id: "b" },
    ]);
    expect(router.state.location.search).toBe("");
  });

  it("停用前说明受影响的线路；剩下的都不能用就直说会失败", async () => {
    setup();
    vi.mocked(api.getLineOverview).mockResolvedValue({
      lines: [
        line([member("a"), member("b", { state: "missing_credential" })]),
      ],
      budget: "normal",
      unassigned_active: [],
    });
    vi.mocked(api.previewProviderDelete).mockResolvedValue(impact);
    vi.mocked(api.updateProvider).mockResolvedValue({
      ...first,
      enabled: false,
      availability: "disabled",
    });
    await open("/providers?id=a");
    await click("停用…");
    expect(api.updateProvider).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog")).toHaveTextContent("请求会失败");
    await click("停用");
    expect(api.updateProvider).toHaveBeenCalledWith("a", { enabled: false });
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });

  it("?new=1 打开新增；按密钥认出供应商，添加后选中并测试，不动线路", async () => {
    setup();
    const created = provider("c", { availability: "unverified" });
    vi.mocked(api.createProvider).mockResolvedValue(created);
    const router = await open("/providers?new=1");
    const dialog = screen.getByRole("dialog");
    fireEvent.change(within(dialog).getByLabelText("密钥"), {
      target: { value: "sk-ant-placeholder" },
    });
    expect(within(dialog).getByLabelText("供应商")).toHaveValue("anthropic");
    await click("添加并测试");
    expect(api.createProvider).toHaveBeenCalledWith(
      expect.objectContaining({
        provider_type: "anthropic",
        api_key: "sk-ant-placeholder",
        requires_api_key: true,
      })
    );
    expect(router.state.location.search).toBe("?id=c");
    expect(api.testProvider).toHaveBeenCalledWith("c");
    expect(api.applyRoutePrimaryChange).not.toHaveBeenCalled();
  });

  it("添加后马上能看到新供应商，不用等测试结束", async () => {
    setup([]);
    const created = provider("c", { availability: "unverified" });
    vi.mocked(api.createProvider).mockImplementation(async () => {
      vi.mocked(api.listProviders).mockResolvedValue([created]);
      return created;
    });
    vi.mocked(api.testProvider).mockReturnValue(new Promise(() => {}));
    await open("/providers?new=1");
    fireEvent.change(screen.getByLabelText("密钥"), {
      target: { value: "sk-ant-placeholder" },
    });
    await click("添加并测试");
    expect(
      await screen.findByRole("heading", { name: "C" })
    ).toBeInTheDocument();
    await edit();
    expect(screen.getByLabelText("名称")).toHaveValue("C");
  });

  it("有没保存的修改时添加供应商，选继续编辑不会卡住也不丢修改", async () => {
    setup();
    const router = await open("/providers?id=a");
    await edit();
    type("名称", "新名字");
    await act(async () => {
      await router.navigate("/providers?id=a&new=1");
    });
    vi.mocked(api.createProvider).mockResolvedValue(provider("c"));
    fireEvent.change(screen.getByLabelText("密钥"), {
      target: { value: "sk-ant-placeholder" },
    });
    await click("添加并测试");
    await click("继续编辑");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.getByLabelText("名称")).toHaveValue("新名字");
  });

  it("自定义服务要填地址和模型，缺了不提交", async () => {
    setup();
    await open("/providers?new=1");
    const dialog = screen.getByRole("dialog");
    fireEvent.change(within(dialog).getByLabelText("供应商"), {
      target: { value: "custom_openai_compatible" },
    });
    await click("添加并测试");
    expect(api.createProvider).not.toHaveBeenCalled();
    expect(
      within(dialog).getAllByText("这里要填").length
    ).toBeGreaterThanOrEqual(3);
  });

  it("本机模型不需要密钥", async () => {
    setup();
    vi.mocked(api.discoverLocalEndpoints).mockResolvedValue([
      {
        name: "Ollama",
        provider_type: "custom_openai_compatible",
        base_url: "http://127.0.0.1:11434/v1",
        host: "127.0.0.1",
        port: 11434,
        reachable: true,
        models: ["qwen3"],
        hint: "",
      },
    ]);
    vi.mocked(api.createProvider).mockResolvedValue(provider("c"));
    await open("/providers");
    expect(api.discoverLocalEndpoints).not.toHaveBeenCalled();
    await click("本地发现");
    expect(
      await screen.findByRole("button", { name: "添加 Ollama" })
    ).toBeInTheDocument();
    await click("添加 Ollama");
    expect(api.createProvider).toHaveBeenCalledWith(
      expect.objectContaining({
        requires_api_key: false,
        default_model: "qwen3",
      })
    );
  });

  it("冷却中能看到原因并立即恢复", async () => {
    setup();
    vi.mocked(api.listProviderRuntimeStatus).mockResolvedValue([
      {
        provider_id: "a",
        available: false,
        consecutive_failures: 3,
        last_error: "HTTP 503",
        last_error_code: null,
        last_error_at: null,
        cooldown_until: new Date(Date.now() + 120_000).toISOString(),
        quota_exhausted: false,
        last_probe_ok: null,
        last_probe_at: null,
        last_probe_latency_ms: null,
        last_probe_error: null,
        updated_at: "",
      },
    ]);
    await open("/providers?id=a");
    await openTab("请求记录");
    expect(screen.getByText(/正在冷却，2 分钟后恢复/)).toBeInTheDocument();
    expect(screen.getByText(/HTTP 503/)).toBeInTheDocument();
    await click("现在就恢复");
    expect(api.resetProviderRuntimeStatus).toHaveBeenCalledWith("a");
  });

  it("列表里直接看出谁在冷却，定时检查的结果也看得到", async () => {
    setup();
    const runtime = {
      provider_id: "a",
      available: false,
      consecutive_failures: 3,
      last_error: "HTTP 503",
      last_error_code: null,
      last_error_at: null,
      cooldown_until: new Date(Date.now() + 120_000).toISOString(),
      quota_exhausted: false,
      last_probe_ok: false,
      last_probe_at: new Date(Date.now() - 180_000).toISOString(),
      last_probe_latency_ms: null,
      last_probe_error: "connection refused",
      updated_at: "",
    };
    vi.mocked(api.listProviderRuntimeStatus).mockResolvedValue([runtime]);
    await open("/providers?id=a");
    await openTab("请求记录");
    const list = screen.getByRole("navigation", { name: "供应商列表" });
    expect(list).toHaveTextContent("冷却中");
    expect(
      screen.getByText(/定时检查：3 分钟前没通过.*connection refused/)
    ).toBeInTheDocument();
  });

  it("没有价格要说没有；改价单独保存并写明计价方式", async () => {
    setup();
    vi.mocked(api.listPriceHistory).mockResolvedValue([]);
    await open("/providers?id=a");
    await openTab("管理模型");
    expect(screen.getByText("没有价格")).toBeInTheDocument();
    await click("model-a 的价格…");
    type("输入", "2");
    expect(screen.getByRole("button", { name: "保存价格" })).toBeDisabled();
    type("输出", "8");
    await click("保存价格");
    expect(api.setModelPrice).toHaveBeenCalledWith({
      provider_id: "a",
      model_pattern: "model-a",
      unit: "usd_per_1m_tokens",
      input_price: 2,
      output_price: 8,
      cache_read_price: null,
      cache_write_price: null,
      request_price: null,
      effective_from: null,
    });
  });

  it("各模型花费：没有价格的不写成 $0", async () => {
    setup();
    const row = {
      request_count: 2,
      success_count: 2,
      error_count: 0,
      success_rate: 1,
      avg_latency_ms: 10,
      cost: 0,
    };
    vi.mocked(api.aggregateProviderDetailStats).mockResolvedValue({
      provider: "A",
      latency_points: [
        {
          timestamp: "2026-12-15T00:00:00Z",
          model: "free",
          latency_ms: 10,
          status_code: 200,
        },
      ],
      model_stats: [
        { ...row, model: "no-price", unpriced_count: 2 },
        { ...row, model: "free", unpriced_count: 0 },
      ],
    });
    await open();
    await openTab("请求记录");
    const cells = (name: string) =>
      screen.getByRole("cell", { name }).closest("tr")!.textContent;
    expect(cells("no-price")).toContain("没有价格");
    expect(cells("free")).toContain("$0.00");
  });
});
