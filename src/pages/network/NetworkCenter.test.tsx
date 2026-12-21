import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderPage } from "@/components/test-utils";
import { networkApi } from "@/lib/networkApi";
import { NetworkCenter } from "./NetworkCenter";
import {
  aiView,
  appsView,
  config,
  connectionsView,
  dnsLookup,
  dnsState,
  gateway,
  httpRequest,
  httpsDebug,
  moduleView,
  overview,
  processesView,
  profile,
  proxyCenter,
  systemProxy,
} from "./testFixtures";

vi.mock("@/lib/networkApi", () => ({
  networkApi: {
    overview: vi.fn(),
    proxyCenter: vi.fn(),
    appsView: vi.fn(),
    connectionsView: vi.fn(),
    disconnectConnection: vi.fn(),
    processesView: vi.fn(),
    observeNow: vi.fn(),
    startupWarnings: vi.fn(),
    getConfig: vi.fn(),
    getActiveProfile: vi.fn(),
    saveProfile: vi.fn(),
    upsertNode: vi.fn(),
    createProfile: vi.fn(),
    deleteProfile: vi.fn(),
    setActiveProfile: vi.fn(),
    exportConfig: vi.fn(),
    importConfig: vi.fn(),
    importClashPreview: vi.fn(),
    importClashConfirm: vi.fn(),
    subscriptionPreviewNew: vi.fn(),
    subscriptionPreviewRefresh: vi.fn(),
    subscriptionConfirm: vi.fn(),
    deleteSubscription: vi.fn(),
    setConnected: vi.fn(),
    systemProxyStatus: vi.fn(),
    setSystemProxy: vi.fn(),
    probeNode: vi.fn(),
    probeAll: vi.fn(),
    terminateProcess: vi.fn(),
    dnsLookup: vi.fn(),
    dnsState: vi.fn(),
    clearDnsCache: vi.fn(),
    appLaunchEnv: vi.fn(),
    resetPolicyQuota: vi.fn(),
    httpsDebugView: vi.fn(),
    httpsDebugGenerateCa: vi.fn(),
    httpsDebugRemoveCa: vi.fn(),
    httpsDebugRequests: vi.fn(),
    httpsDebugClearCapture: vi.fn(),
    moduleView: vi.fn(),
    modulePreview: vi.fn(),
    moduleImport: vi.fn(),
    moduleSetEnabled: vi.fn(),
    moduleRemove: vi.fn(),
    aiView: vi.fn(),
  },
  errorText: (error: unknown) =>
    error instanceof Error
      ? error.message
      : typeof error === "string"
        ? error
        : ((error as { message?: string })?.message ?? String(error)),
}));

const api = vi.mocked(networkApi);

async function open(section: string) {
  return renderPage(<NetworkCenter />, {
    path: "/network/:section",
    route: `/network/${section}`,
  });
}

function last<T>(items: T[]): T {
  return items[items.length - 1];
}

const click = (name: string | RegExp) =>
  fireEvent.click(screen.getByRole("button", { name }));

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  const prof = profile();
  const cfg = config(prof);
  api.overview.mockResolvedValue(overview());
  api.proxyCenter.mockResolvedValue(proxyCenter(prof));
  api.getActiveProfile.mockResolvedValue(prof);
  api.getConfig.mockResolvedValue(cfg);
  api.appsView.mockResolvedValue(appsView());
  api.connectionsView.mockResolvedValue(connectionsView());
  api.disconnectConnection.mockResolvedValue(true);
  api.processesView.mockResolvedValue(processesView());
  api.startupWarnings.mockResolvedValue([]);
  api.saveProfile.mockResolvedValue(cfg);
  api.upsertNode.mockResolvedValue(cfg);
  api.createProfile.mockResolvedValue(cfg);
  api.deleteProfile.mockResolvedValue(cfg);
  api.setActiveProfile.mockResolvedValue(cfg);
  api.exportConfig.mockResolvedValue({
    json: '{"version":1}',
    secret_note: "不含凭据",
  });
  api.importConfig.mockResolvedValue(cfg);
  api.importClashPreview.mockResolvedValue({
    preview_id: "clash_1",
    can_confirm: true,
    secret_count: 1,
    profile: prof,
    report: {
      source: "clash",
      issues: [],
      converted_nodes: 2,
      converted_groups: 1,
      converted_rules: 3,
      unsupported_nodes: ["vmess"],
      unsupported_sections: [],
    },
    blocking_issues: [],
  });
  api.importClashConfirm.mockResolvedValue(cfg);
  api.subscriptionPreviewNew.mockResolvedValue({
    plan_id: "plan_1",
    can_confirm: true,
    summary: {
      subscription_id: "sub_1",
      name: "Sub",
      source_label: "example",
      added: 2,
      updated: 0,
      removed: 1,
      unchanged: 3,
      added_nodes: [],
      updated_nodes: [],
      removed_nodes: [],
      issues: [],
      blocking: false,
      usage: null,
    },
    blocking_issues: [],
  });
  api.subscriptionPreviewRefresh.mockResolvedValue({
    plan_id: "plan_2",
    can_confirm: true,
    summary: {
      subscription_id: "sub_1",
      name: "Sub",
      source_label: "example",
      added: 1,
      updated: 0,
      removed: 0,
      unchanged: 3,
      added_nodes: [],
      updated_nodes: [],
      removed_nodes: [],
      issues: [],
      blocking: false,
      usage: null,
    },
    blocking_issues: [],
  });
  api.subscriptionConfirm.mockResolvedValue(cfg);
  api.deleteSubscription.mockResolvedValue(cfg);
  api.setConnected.mockResolvedValue({
    status: gateway({ state: "running" }),
    system_proxy: systemProxy(),
    warnings: [],
  });
  api.setSystemProxy.mockResolvedValue(
    systemProxy({ owned: true, state: "active", detail: "已接管" })
  );
  api.probeNode.mockResolvedValue({
    outbound_id: "out_node_tokyo",
    kind: "trojan",
    target: "www.gstatic.com:80",
    available: true,
    handshake: "ok",
    tcp: true,
    latency_ms: 42,
    detail: "ok",
    checked_at_ms: 20,
  });
  api.probeAll.mockResolvedValue([]);
  api.terminateProcess.mockResolvedValue({
    pid: 4321,
    signal: "term",
    signal_sent: true,
    exited: true,
    waited_ms: 120,
    detail: "进程已退出",
  });
  api.dnsLookup.mockResolvedValue(dnsLookup());
  api.dnsState.mockResolvedValue(dnsState());
  api.clearDnsCache.mockResolvedValue(null);
  api.resetPolicyQuota.mockResolvedValue(cfg);
  api.httpsDebugView.mockResolvedValue(httpsDebug());
  api.httpsDebugGenerateCa.mockResolvedValue(httpsDebug({ ca_present: true }));
  api.httpsDebugRemoveCa.mockResolvedValue(
    httpsDebug({ ca_present: false, ca_fingerprint: null, ca_cert_pem: null })
  );
  api.httpsDebugRequests.mockResolvedValue([httpRequest()]);
  api.httpsDebugClearCapture.mockResolvedValue(1);
  api.moduleView.mockResolvedValue(moduleView());
  api.modulePreview.mockResolvedValue({
    name: "Demo",
    description: "demo module",
    rule_lines: ["DOMAIN api.example.com"],
    requested_hosts: ["api.example.com"],
    unauthorized_hosts: [],
    script_previews: [
      {
        name: "demo.js",
        stage: "http_request",
        supported: false,
        notes: ["仅预览"],
      },
    ],
    external_resources: [],
    unsupported: [],
    effective: ["header_rewrite"],
    preview_only: ["js_script"],
    rule_status: "preview",
    header_status: "effective",
    can_enable: true,
    blockers: [],
    warnings: [],
  });
  api.moduleImport.mockResolvedValue(moduleView());
  api.moduleSetEnabled.mockResolvedValue(moduleView({ active: 1 }));
  api.moduleRemove.mockResolvedValue(moduleView({ modules: [] }));
  api.aiView.mockResolvedValue(aiView());
});

describe("NetworkCenter overview and shell", () => {
  it("renders the real overview and connects or disconnects through the gateway", async () => {
    api.overview.mockResolvedValue(
      overview({ gateway: gateway({ state: "disabled" }) })
    );
    const first = await open("overview");
    expect((await screen.findAllByText("Default")).length).toBeGreaterThan(0);
    click("连接");
    await waitFor(() =>
      expect(api.setConnected).toHaveBeenCalledWith(true, false)
    );
    first.unmount();

    api.overview.mockResolvedValue(overview());
    await open("overview");
    expect(await screen.findByText("512 B/s")).toBeInTheDocument();
    click("断开");
    await waitFor(() =>
      expect(api.setConnected).toHaveBeenCalledWith(false, false)
    );
  });

  it("shows blocking issues honestly instead of pretending everything works", async () => {
    api.overview.mockResolvedValue(
      overview({
        blocking_issues: [
          {
            severity: "blocking",
            code: "tun_not_implemented",
            field: "inbound.tun_enabled",
            message: "通用 TUN 未实现",
          },
        ],
      })
    );
    await open("overview");
    expect(await screen.findByText("通用 TUN 未实现")).toBeInTheDocument();
    expect(screen.getByText(/tun_not_implemented/)).toBeInTheDocument();
  });
});

describe("Proxy workspace", () => {
  it("probes nodes, persists favorites, adds nodes through the secret-aware command, and forces system proxy takeover", async () => {
    const prof = profile();
    api.proxyCenter.mockResolvedValue(
      proxyCenter(prof, {
        system_proxy: systemProxy({
          state: "occupied",
          detail: "被 127.0.0.1:7898 占用",
        }),
      })
    );
    await open("proxy");
    expect((await screen.findAllByText("Tokyo")).length).toBeGreaterThan(0);
    expect(screen.getByText("88 ms")).toBeInTheDocument();

    const tokyoRow = screen
      .getAllByText("Tokyo")
      .map((el) => el.closest("tr"))
      .find((row): row is HTMLTableRowElement => row !== null) as HTMLElement;
    fireEvent.click(within(tokyoRow).getByRole("button", { name: "测速" }));
    await waitFor(() =>
      expect(api.probeNode).toHaveBeenCalledWith("node_tokyo")
    );

    const favoriteButtons = screen.getAllByRole("button", { name: "收藏" });
    fireEvent.click(favoriteButtons[0]);
    await waitFor(() => expect(api.saveProfile).toHaveBeenCalled());
    const saved = last(api.saveProfile.mock.calls)[0] as ReturnType<
      typeof profile
    >;
    expect(saved.nodes.find((n) => n.id === "node_tokyo")?.favorite).toBe(true);

    click("强制接管");
    await waitFor(() =>
      expect(api.setSystemProxy).toHaveBeenCalledWith(true, true)
    );

    click("添加节点");
    const dialog = screen.getByRole("dialog", { name: "添加节点" });
    fireEvent.change(within(dialog).getByLabelText("名称"), {
      target: { value: "New Socks" },
    });
    fireEvent.change(within(dialog).getByLabelText("服务器"), {
      target: { value: "127.0.0.1" },
    });
    fireEvent.change(within(dialog).getByLabelText("端口"), {
      target: { value: "1081" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "保存" }));
    await waitFor(() => expect(api.upsertNode).toHaveBeenCalled());
    const [node, secret] = last(api.upsertNode.mock.calls)!;
    expect(node.label).toBe("New Socks");
    expect(node.protocol).toBe("socks5");
    expect(node.port).toBe(1081);
    expect(secret).toBeNull();
  });

  it("previews Clash import, shows compatibility issues, and asks before confirming", async () => {
    await open("proxy");
    await screen.findAllByText("Tokyo");
    click("导入配置");
    const dialog = screen.getByRole("dialog", { name: "导入 Clash 配置" });
    fireEvent.change(within(dialog).getByLabelText("Clash YAML"), {
      target: { value: "proxies:\n  - name: A\n    type: vmess" },
    });
    fireEvent.click(
      within(dialog).getByRole("button", { name: "预览转换结果" })
    );
    await waitFor(() =>
      expect(api.importClashPreview).toHaveBeenCalledWith(
        "proxies:\n  - name: A\n    type: vmess",
        undefined
      )
    );
    expect(
      await within(dialog).findByText(/已转换：2 节点/)
    ).toBeInTheDocument();
    expect(within(dialog).getByText(/未支持的节点/)).toBeInTheDocument();
    fireEvent.click(within(dialog).getByRole("button", { name: "确认导入" }));
    await waitFor(() =>
      expect(api.importClashConfirm).toHaveBeenCalledWith("clash_1")
    );
  });
});

describe("Apps workspace", () => {
  it("shows quotas and launch env, and pins an observed app with a real fixed exit", async () => {
    await open("apps");
    expect(await screen.findByText("Browser")).toBeInTheDocument();
    expect(screen.getByText(/已用 10.0 MB \/ 100 MB/)).toBeInTheDocument();
    expect(
      screen.getByText(/HTTP_PROXY=http:\/\/127.0.0.1:40001/)
    ).toBeInTheDocument();

    click("为此应用设置策略");
    const dialog = screen.getByRole("dialog", { name: "应用网络策略" });
    expect(
      within(dialog).getByDisplayValue("com.example.safari")
    ).toBeInTheDocument();
    fireEvent.change(within(dialog).getByLabelText("显示名称"), {
      target: { value: "Safari Browser" },
    });
    fireEvent.change(within(dialog).getByLabelText("网络策略"), {
      target: { value: "fixed" },
    });
    const targetSelects = within(dialog).getAllByLabelText("出口");
    fireEvent.change(targetSelects[0], {
      target: { value: "outbound:node_tokyo" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "保存" }));
    await waitFor(() => expect(api.saveProfile).toHaveBeenCalled());
    const saved = last(api.saveProfile.mock.calls)[0] as ReturnType<
      typeof profile
    >;
    const pinned = saved.app_policies.find(
      (p) => p.identity_key === "bundle:com.example.safari"
    );
    expect(pinned?.label).toBe("Safari Browser");
    expect(pinned?.mode).toBe("fixed");
    expect(pinned?.target).toEqual({ kind: "outbound", id: "node_tokyo" });
  });
});

describe("Connections and HTTP requests", () => {
  it("disconnects a controllable gateway connection while marking system-observed ones as unverified", async () => {
    await open("connections");
    expect(await screen.findByText("api.example.com:443")).toBeInTheDocument();
    const gatewayPanel = screen.getByRole("region", { name: "网关接管连接" });
    fireEvent.click(within(gatewayPanel).getByRole("button", { name: "断开" }));
    await waitFor(() =>
      expect(api.disconnectConnection).toHaveBeenCalledWith(9)
    );

    click(/系统观测连接/);
    expect(await screen.findByText("93.184.216.34:443")).toBeInTheDocument();
    expect(screen.getByText("未验证（仅观测）")).toBeInTheDocument();
    fireEvent.click(screen.getByText("93.184.216.34:443"));
    expect(await screen.findByText("仅系统观测")).toBeInTheDocument();
  });

  it("opens HTTP requests as a separate view and displays redacted captures", async () => {
    await open("http");
    expect(
      await screen.findByText("https://api.example.com/v1")
    ).toBeInTheDocument();
    expect(screen.getByText("200")).toBeInTheDocument();
    fireEvent.click(screen.getByText("https://api.example.com/v1"));
    expect(await screen.findByText(/Authorization:/)).toBeInTheDocument();
    expect(screen.getByText("[REDACTED]")).toBeInTheDocument();
    expect(screen.getByText("敏感值已脱敏")).toBeInTheDocument();
  });
});

describe("Processes workspace", () => {
  it("filters by network activity, protects system processes, and sends identity-revalidated signals", async () => {
    await open("processes");
    expect(await screen.findByText("Safari")).toBeInTheDocument();
    expect(screen.queryByText("launchd")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "全部进程" }));
    expect(await screen.findByText("launchd")).toBeInTheDocument();

    const launchdRow = screen.getByText("launchd").closest("tr") as HTMLElement;
    fireEvent.click(
      within(launchdRow).getByRole("button", { name: "结束进程" })
    );
    let dialog = screen.getByRole("dialog");
    expect(
      within(dialog).getByRole("button", { name: "结束进程" })
    ).toBeDisabled();
    expect(within(dialog).getAllByText(/系统关键进程/).length).toBeGreaterThan(
      0
    );
    fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));

    const safariRow = screen.getByText("Safari").closest("tr") as HTMLElement;
    fireEvent.click(
      within(safariRow).getByRole("button", { name: "结束进程" })
    );
    dialog = screen.getByRole("dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "结束进程" }));
    await waitFor(() =>
      expect(api.terminateProcess).toHaveBeenCalledWith({
        pid: 4321,
        expected_started_at: "Mon Dec 21 10:00:00 2026",
        expected_executable: "/Applications/Safari.app/Contents/MacOS/Safari",
        signal: "term",
      })
    );
    expect(await screen.findByText(/进程已退出/)).toBeInTheDocument();
  });
});

describe("Rules workspace", () => {
  it("keeps a draft separate from polling and saves global rules and AI routing", async () => {
    await open("rules");
    const rulesPanel = await screen.findByRole("region", { name: "全局规则" });
    const valueInputs = within(rulesPanel).getAllByLabelText("匹配值");
    fireEvent.change(valueInputs[0], { target: { value: "new.example" } });
    fireEvent.click(within(rulesPanel).getByRole("button", { name: "保存" }));
    await waitFor(() => expect(api.saveProfile).toHaveBeenCalled());
    let saved = last(api.saveProfile.mock.calls)[0] as ReturnType<
      typeof profile
    >;
    expect(saved.rules[0].value).toBe("new.example");

    const aiPanel = screen.getByRole("region", { name: "AI 网络路由" });
    fireEvent.click(
      within(aiPanel).getByRole("switch", {
        name: "让 Model Gateway 上游请求经网络中心 AI 入口",
      })
    );
    fireEvent.click(within(aiPanel).getByRole("button", { name: "保存" }));
    await waitFor(() =>
      expect(api.saveProfile.mock.calls.length).toBeGreaterThan(1)
    );
    saved = last(api.saveProfile.mock.calls)[0] as ReturnType<typeof profile>;
    expect(saved.ai_routing.enabled).toBe(false);
  });
});

describe("DNS workspace", () => {
  it("resolves through the runtime and saves DNS policy changes", async () => {
    await open("dns");
    const hostInput = await screen.findByLabelText("域名");
    fireEvent.change(hostInput, { target: { value: "example.com" } });
    click("在线解析测试");
    await waitFor(() =>
      expect(api.dnsLookup).toHaveBeenCalledWith("example.com")
    );
    expect(await screen.findByText("93.184.216.34")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("switch", { name: "启用 IPv6" }));
    click("保存");
    await waitFor(() => expect(api.saveProfile).toHaveBeenCalled());
    const saved = last(api.saveProfile.mock.calls)[0] as ReturnType<
      typeof profile
    >;
    expect(saved.dns.ipv6).toBe(false);
  });
});

describe("HTTPS debug workspace", () => {
  it("generates a CA and persists exact-host capture policy", async () => {
    api.httpsDebugView.mockResolvedValue(
      httpsDebug({ ca_present: false, ca_fingerprint: null, ca_cert_pem: null })
    );
    await open("mitm");
    expect(await screen.findByText("未生成")).toBeInTheDocument();
    click("生成调试 CA");
    await waitFor(() => expect(api.httpsDebugGenerateCa).toHaveBeenCalled());

    const hosts = screen.getByLabelText("授权域名（精确匹配，每行一个）");
    fireEvent.change(hosts, {
      target: { value: "api.example.com\napi2.example.com" },
    });
    fireEvent.click(screen.getByRole("switch", { name: "启用 HTTPS 调试" }));
    click("保存抓包设置");
    await waitFor(() => expect(api.saveProfile).toHaveBeenCalled());
    const saved = last(api.saveProfile.mock.calls)[0] as ReturnType<
      typeof profile
    >;
    expect(saved.capture.mitm_enabled).toBe(true);
    expect(saved.capture.authorized_hosts).toEqual([
      "api.example.com",
      "api2.example.com",
    ]);
  });
});

describe("Modules workspace", () => {
  it("previews syntax before import and toggles modules transactionally", async () => {
    await open("modules");
    expect(await screen.findByText("Demo")).toBeInTheDocument();
    const toggle = screen.getByRole("switch", { name: "启用 Demo" });
    fireEvent.click(toggle);
    await waitFor(() =>
      expect(api.moduleSetEnabled).toHaveBeenCalledWith("m-demo", true)
    );

    const editor = screen.getByRole("textbox", { name: "导入模块 .sgmodule" });
    fireEvent.change(editor, {
      target: {
        value: "#!name=Demo\n[Rule]\nDOMAIN-SUFFIX,example.com,DIRECT",
      },
    });
    click("预览");
    await waitFor(() => expect(api.modulePreview).toHaveBeenCalled());
    expect(await screen.findByText("demo module")).toBeInTheDocument();
    click("确认导入（默认停用）");
    await waitFor(() => expect(api.moduleImport).toHaveBeenCalled());
  });
});

describe("AI correlation workspace", () => {
  it("shows correlated gateway-controlled paths with evidence", async () => {
    await open("ai");
    expect(await screen.findByText("req_1")).toBeInTheDocument();
    expect(screen.getByText("Example AI")).toBeInTheDocument();
    expect(screen.getByText("经网关接管")).toBeInTheDocument();
    expect(screen.getByText(/#9 api\.example\.com:443/)).toBeInTheDocument();
    expect(screen.getByText(/仅基于目标域名与时间窗关联/)).toBeInTheDocument();
  });
});

describe("Settings workspace", () => {
  it("manages profiles, exports without secrets, and saves inbound settings", async () => {
    await open("settings");
    expect((await screen.findAllByText("Default")).length).toBeGreaterThan(0);

    fireEvent.click(screen.getByRole("switch", { name: "连接时接管系统代理" }));
    click("保存基本设置");
    await waitFor(() => expect(api.saveProfile).toHaveBeenCalled());
    const saved = last(api.saveProfile.mock.calls)[0] as ReturnType<
      typeof profile
    >;
    expect(saved.inbound.system_proxy).toBe(true);

    click("导出原生配置");
    const exportDialog = await screen.findByRole("dialog", {
      name: "导出原生配置",
    });
    expect(within(exportDialog).getByText("不含凭据")).toBeInTheDocument();
    const closeButtons = within(exportDialog).getAllByRole("button", {
      name: "关闭",
    });
    fireEvent.click(closeButtons[closeButtons.length - 1]);

    click("新建配置");
    const createDialog = screen.getByRole("dialog", { name: "新建配置" });
    fireEvent.change(within(createDialog).getByLabelText("配置名称"), {
      target: { value: "Work" },
    });
    fireEvent.click(within(createDialog).getByRole("button", { name: "保存" }));
    await waitFor(() => expect(api.createProfile).toHaveBeenCalledWith("Work"));
  });
});
