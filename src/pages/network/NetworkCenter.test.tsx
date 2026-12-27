import {
  act,
  fireEvent,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { Route, Routes } from "react-router-dom";
import { renderPage, renderWithProviders } from "@/components/test-utils";
import { networkApi } from "@/lib/networkApi";
import { NetworkCenter } from "./NetworkCenter";
import {
  aiView,
  appsView,
  coexistenceView,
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
  takeoverView,
  transparentCenter,
  tunCenter,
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
    resolveImportInput: vi.fn(),
    takePendingDeeplink: vi.fn(),
    subscriptionPreviewNew: vi.fn(),
    outlinePreviewNew: vi.fn(),
    subscriptionPreviewRefresh: vi.fn(),
    subscriptionConfirm: vi.fn(),
    deleteSubscription: vi.fn(),
    setConnected: vi.fn(),
    systemProxyStatus: vi.fn(),
    setSystemProxy: vi.fn(),
    transparentStatus: vi.fn(),
    setTransparentEnabled: vi.fn(),
    transparentUninstall: vi.fn(),
    tunStatus: vi.fn(),
    tunCoexistence: vi.fn(),
    setTunEnabled: vi.fn(),
    takeoverView: vi.fn(),
    applyTakeoverMode: vi.fn(),
    retryRecovery: vi.fn(),
    installTunHelper: vi.fn(),
    openExtensionSettings: vi.fn(),
    probeNode: vi.fn(),
    probeAll: vi.fn(),
    terminateProcess: vi.fn(),
    dnsLookup: vi.fn(),
    dnsState: vi.fn(),
    clearDnsCache: vi.fn(),
    appLaunchEnv: vi.fn(),
    resetPolicyQuota: vi.fn(),
    disconnectAppConnections: vi.fn(),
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
    installedApps: vi.fn(),
    appIcon: vi.fn(),
  },
  errorText: (error: unknown) =>
    error instanceof Error
      ? error.message
      : typeof error === "string"
        ? error
        : ((error as { message?: string })?.message ?? String(error)),
}));

const api = vi.mocked(networkApi);

function open(section: string) {
  return renderPage(<NetworkCenter />, {
    path: "/network/:section",
    route: `/network/${section}`,
  });
}

function last<T>(items: T[]): T {
  return items[items.length - 1];
}

beforeEach(() => {
  vi.clearAllMocks();
  localStorage.clear();
  api.takePendingDeeplink.mockResolvedValue(null);
  api.resolveImportInput.mockImplementation(async (input: string) => ({
    kind: "config_text" as const,
    format: "clash_yaml",
    text: input,
  }));
  const prof = profile();
  const cfg = config(prof);
  api.overview.mockResolvedValue(overview());
  api.proxyCenter.mockResolvedValue(proxyCenter(prof));
  api.transparentStatus.mockResolvedValue(transparentCenter());
  api.setTransparentEnabled.mockResolvedValue(transparentCenter());
  api.tunStatus.mockResolvedValue(tunCenter());
  api.tunCoexistence.mockResolvedValue(coexistenceView());
  api.setTunEnabled.mockResolvedValue(tunCenter());
  api.takeoverView.mockResolvedValue(takeoverView());
  api.applyTakeoverMode.mockImplementation(async (mode) =>
    takeoverView({ active_mode: mode, configured_mode: mode })
  );
  api.retryRecovery.mockResolvedValue(takeoverView());
  api.installTunHelper.mockResolvedValue(tunCenter().host);
  api.openExtensionSettings.mockResolvedValue(null);
  api.transparentUninstall.mockResolvedValue({
    removed: { ok: true },
    deactivated: { ok: true },
    host: transparentCenter().host,
  });
  api.getActiveProfile.mockResolvedValue(prof);
  api.getConfig.mockResolvedValue(cfg);
  api.appsView.mockResolvedValue(appsView());
  api.connectionsView.mockResolvedValue(connectionsView());
  api.disconnectConnection.mockResolvedValue(true);
  api.disconnectAppConnections.mockResolvedValue(1);
  api.processesView.mockResolvedValue(processesView());
  api.observeNow.mockResolvedValue({
    connections: [],
    traffic: [],
    coverage: {
      source: "netstat",
      process_count: 0,
      connection_count: 0,
      active_processes_with_traffic: 0,
      limitations: [],
    },
    sampled_at_ms: 1,
  });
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
  api.outlinePreviewNew.mockResolvedValue({
    plan_id: "outline_plan_1",
    can_confirm: true,
    summary: {
      subscription_id: "sub_outline",
      name: "Outline 动态",
      source_label: "Outline · keys.example.com",
      added: 1,
      updated: 0,
      removed: 0,
      unchanged: 0,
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
  api.installedApps.mockResolvedValue([
    {
      identity_key: "bundle:com.example.notes",
      label: "Notes",
      bundle_id: "com.example.notes",
      path: "/Applications/Notes.app/Contents/MacOS/Notes",
      bundle_path: "/Applications/Notes.app",
    },
  ]);
  api.appIcon.mockResolvedValue(null);
});

describe("Network shell", () => {
  it("groups legacy network routes by task and separates proxy state from observation", async () => {
    api.overview.mockResolvedValue(
      overview({ gateway: gateway({ state: "disabled", listen: null }) })
    );
    await open("overview");
    const nav = await screen.findByRole("navigation", { name: "网络中心" });
    expect(
      within(nav)
        .getAllByRole("link")
        .map((link) => link.textContent)
    ).toEqual(["代理", "活动", "分流", "调试", "设置"]);
    expect(await screen.findByText("代理服务已停止")).toBeInTheDocument();
    expect(screen.queryByText("当前出口")).toBeNull();
    expect(await screen.findByText("接管范围")).toBeInTheDocument();
    expect(screen.queryByRole("switch", { name: "原生 TUN 模式" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "启动代理服务" }));
    await waitFor(() =>
      expect(api.setConnected).toHaveBeenCalledWith(true, false)
    );
    for (const [group, links] of [
      ["代理", ["默认出口", "策略组", "订阅", "接管方式"]],
      ["活动", ["连接", "进程", "AI 链路"]],
      ["分流", ["应用策略", "规则与规则集", "DNS 策略"]],
      ["调试", ["HTTP 请求", "HTTPS 授权", "DNS 查询", "网络诊断"]],
      [
        "设置",
        ["配置管理", "启动与端口", "终端代理", "Surge 模块", "系统扩展"],
      ],
    ] as const) {
      fireEvent.click(within(nav).getByRole("link", { name: group }));
      const sub = await screen.findByRole("navigation", { name: group });
      expect(
        within(sub)
          .getAllByRole("link")
          .map((link) => link.textContent)
      ).toEqual(links);
    }
  });

  it("starts only the local proxy service from the shell without silently applying a saved takeover mode", async () => {
    const prof = profile();
    prof.inbound.transparent_enabled = true;
    const stopped = gateway({ state: "disabled", listen: null });
    api.getActiveProfile.mockResolvedValue(prof);
    api.overview.mockResolvedValue(overview({ gateway: stopped }));
    api.proxyCenter.mockResolvedValue(proxyCenter(prof, { gateway: stopped }));
    api.takeoverView.mockResolvedValue(
      takeoverView({
        active_mode: "none",
        configured_mode: "transparent",
        proxy_service: { running: false, state: "disabled", listen: null },
      })
    );
    await open("proxy");
    expect(await screen.findByText("代理服务已停止")).toBeInTheDocument();
    expect(screen.getByText(/已选择 智能应用代理/)).toBeInTheDocument();
    fireEvent.click(
      await screen.findByRole("button", { name: "启动代理服务" })
    );
    await waitFor(() =>
      expect(api.setConnected).toHaveBeenCalledWith(true, false)
    );
    expect(api.applyTakeoverMode).not.toHaveBeenCalled();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("explains the local HTTPS authorization requirement on import", async () => {
    await open("settings");
    fireEvent.click(
      await screen.findByRole("button", { name: "导入原生配置" })
    );
    expect(await screen.findByRole("dialog")).toHaveTextContent(
      "导入后需在「HTTPS 授权」中重新开启解密"
    );
  });

  it("switches takeover only through the unified main action after an explicit selection", async () => {
    const prof = profile();
    prof.inbound.system_proxy = true;
    api.getActiveProfile.mockResolvedValue(prof);
    api.proxyCenter.mockResolvedValue(
      proxyCenter(prof, {
        system_proxy: systemProxy({ owned: true, state: "active" }),
      })
    );
    api.takeoverView.mockResolvedValue(
      takeoverView({
        active_mode: "system_proxy",
        configured_mode: "system_proxy",
        modes: {
          system_proxy: {
            state: "active",
            available: true,
            raw_state: "active",
          },
        },
      })
    );
    await open("takeover");
    expect(
      await screen.findByRole("radio", { name: "系统代理" })
    ).toBeChecked();
    fireEvent.click(screen.getByRole("radio", { name: "智能应用代理" }));
    expect(api.applyTakeoverMode).not.toHaveBeenCalled();
    expect(
      screen.getByText(/将先安全停止当前 系统代理 接管/)
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "切换接管方式" }));
    await waitFor(() =>
      expect(api.applyTakeoverMode).toHaveBeenCalledWith("transparent", false)
    );
    expect(api.setTransparentEnabled).not.toHaveBeenCalled();
    expect(api.setSystemProxy).not.toHaveBeenCalled();
  });

  it("shows partial outcomes when stopping the local proxy", async () => {
    api.setConnected.mockResolvedValueOnce({
      status: gateway({ state: "disabled" }),
      system_proxy: systemProxy(),
      warnings: ["系统代理未能正常恢复"],
    });
    await open("proxy");
    fireEvent.click(
      await screen.findByRole("button", { name: "停止代理服务" })
    );
    expect(await screen.findByText("系统代理未能正常恢复")).toBeInTheDocument();
    expect(api.setConnected).toHaveBeenCalledWith(false, false);
  });

  it("keeps node and subscription tools in separate workspaces", async () => {
    await open("groups");
    expect(
      await screen.findByRole("region", { name: /策略组/ })
    ).toBeInTheDocument();
    expect(screen.queryByText("88 ms")).toBeNull();
    fireEvent.click(screen.getByRole("link", { name: "订阅" }));
    expect(
      await screen.findByRole("region", { name: /订阅/ })
    ).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: /策略组/ })).toBeNull();
  });
});

describe("Unified network takeover UX", () => {
  it("keeps proxy service control separate and stops takeover while keeping the service running", async () => {
    api.takeoverView.mockResolvedValue(
      takeoverView({
        active_mode: "transparent",
        configured_mode: "transparent",
        modes: { transparent: { state: "active", available: true } },
        recovery: { state: "ready", can_retry: false },
      })
    );
    api.applyTakeoverMode.mockResolvedValue(
      takeoverView({
        active_mode: "local_proxy",
        configured_mode: "local_proxy",
      })
    );
    await open("takeover");
    fireEvent.click(await screen.findByRole("radio", { name: "仅本地代理" }));
    expect(api.applyTakeoverMode).not.toHaveBeenCalled();
    expect(
      screen.getByText(/将停止当前 智能应用代理 接管/)
    ).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "停止接管并保留代理服务" })
    );
    await waitFor(() =>
      expect(api.applyTakeoverMode).toHaveBeenCalledWith("local_proxy", false)
    );
    expect(
      await screen.findByText(/已停止自动接管，代理服务保持运行/)
    ).toBeVisible();
    expect(screen.getByTestId("proxy-service-toggle")).toHaveTextContent(
      "停止代理服务"
    );
    expect(api.setConnected).not.toHaveBeenCalled();
    expect(api.setTransparentEnabled).not.toHaveBeenCalled();
  });

  it("starts and stops the proxy service independently and surfaces backend warnings", async () => {
    api.takeoverView.mockResolvedValue(
      takeoverView({
        active_mode: "system_proxy",
        configured_mode: "system_proxy",
        modes: {
          system_proxy: {
            state: "active",
            available: true,
            raw_state: "active",
          },
        },
      })
    );
    api.setConnected.mockResolvedValue({
      status: gateway({ state: "disabled", listen: null }),
      system_proxy: systemProxy(),
      warnings: ["系统代理恢复存在提示"],
    });
    await open("takeover");
    const serviceToggle = await screen.findByTestId("proxy-service-toggle");
    expect(serviceToggle).toHaveTextContent("停止代理服务");
    fireEvent.click(serviceToggle);
    await waitFor(() =>
      expect(api.setConnected).toHaveBeenCalledWith(false, false)
    );
    expect(await screen.findByText(/系统代理恢复存在提示/)).toBeInTheDocument();
    expect(
      await screen.findByText(/代理服务已停止，相关接管已安全释放/)
    ).toBeVisible();
    expect(api.applyTakeoverMode).not.toHaveBeenCalled();
    expect(api.setSystemProxy).not.toHaveBeenCalled();
  });

  it("enables local proxy only from a stopped service without applying another takeover", async () => {
    api.takeoverView.mockResolvedValue(
      takeoverView({
        active_mode: "none",
        configured_mode: "local_proxy",
        proxy_service: { running: false, state: "disabled", listen: null },
      })
    );
    api.setConnected.mockResolvedValue({
      status: gateway({ state: "running", listen: "127.0.0.1:5353" }),
      system_proxy: systemProxy(),
      warnings: [],
    });
    await open("takeover");
    fireEvent.click(
      await screen.findByRole("button", { name: "启用仅本地代理" })
    );
    await waitFor(() =>
      expect(api.setConnected).toHaveBeenCalledWith(true, false)
    );
    expect(api.applyTakeoverMode).not.toHaveBeenCalled();
    expect(await screen.findByText(/已启用仅本地代理/)).toBeVisible();
  });

  it("starts the shared service as part of enabling a selected takeover from stopped state", async () => {
    api.takeoverView.mockResolvedValue(
      takeoverView({
        configured_mode: "transparent",
        active_mode: "none",
        proxy_service: { running: false, state: "disabled", listen: null },
        modes: {
          transparent: { state: "not_installed", available: true },
        },
      })
    );
    api.applyTakeoverMode.mockResolvedValue(
      takeoverView({
        active_mode: "transparent",
        configured_mode: "transparent",
        modes: { transparent: { state: "active", available: true } },
        recovery: { state: "ready", can_retry: false },
      })
    );
    await open("takeover");
    const install = await screen.findByTestId("takeover-main-action");
    expect(install).toHaveTextContent("安装系统扩展");
    fireEvent.click(install);
    await waitFor(() =>
      expect(api.applyTakeoverMode).toHaveBeenCalledWith("transparent", false)
    );
    expect(api.setConnected).not.toHaveBeenCalled();
  });

  it("offers reinstall onboarding for a mismatched TUN network service", async () => {
    api.takeoverView.mockResolvedValue(
      takeoverView({
        configured_mode: "tun",
        modes: {
          tun: {
            state: "version_mismatch",
            available: false,
            installable: true,
            helper_state: "version_mismatch",
            installed_present: true,
          },
        },
      })
    );
    await open("takeover");
    expect(
      await screen.findByText(/网络服务与当前应用版本不一致/)
    ).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "重新安装网络服务" }));
    await waitFor(() => expect(api.installTunHelper).toHaveBeenCalled());
    expect(api.setTunEnabled).not.toHaveBeenCalled();
    expect(api.applyTakeoverMode).not.toHaveBeenCalled();
  });

  it("disables repeated apply actions while the unified operation is pending", async () => {
    let resolvePending!: (value: ReturnType<typeof takeoverView>) => void;
    const pending = new Promise<ReturnType<typeof takeoverView>>((resolve) => {
      resolvePending = resolve;
    });
    api.takeoverView.mockResolvedValue(
      takeoverView({
        active_mode: "none",
        configured_mode: "local_proxy",
        proxy_service: { running: false, state: "disabled", listen: null },
      })
    );
    api.applyTakeoverMode.mockReturnValue(pending);
    await open("takeover");
    fireEvent.click(await screen.findByRole("radio", { name: "智能应用代理" }));
    const action = screen.getByTestId("takeover-main-action");
    fireEvent.click(action);
    await waitFor(() => expect(action).toBeDisabled());
    fireEvent.click(action);
    expect(api.applyTakeoverMode).toHaveBeenCalledTimes(1);
    resolvePending(
      takeoverView({
        active_mode: "transparent",
        configured_mode: "transparent",
        modes: { transparent: { state: "active", available: true } },
      })
    );
    await waitFor(() =>
      expect(screen.getByText(/已启用智能应用代理接管/)).toBeVisible()
    );
  });

  it("keeps the previous active mode truthful when a switch fails", async () => {
    api.takeoverView.mockResolvedValue(
      takeoverView({
        active_mode: "system_proxy",
        configured_mode: "system_proxy",
        modes: {
          system_proxy: {
            state: "active",
            available: true,
            raw_state: "active",
          },
        },
        recovery: { state: "ready", can_retry: false },
      })
    );
    api.applyTakeoverMode.mockRejectedValue(new Error("切换失败，已回滚"));
    await open("takeover");
    fireEvent.click(await screen.findByRole("radio", { name: "智能应用代理" }));
    fireEvent.click(screen.getByTestId("takeover-main-action"));
    expect(await screen.findByText("切换失败，已回滚")).toBeInTheDocument();
    await waitFor(() =>
      expect(api.takeoverView.mock.calls.length).toBeGreaterThan(1)
    );
    expect(screen.getAllByText("已接管").length).toBeGreaterThan(0);
    expect(screen.getByRole("radio", { name: "智能应用代理" })).toBeChecked();
    expect(screen.getByRole("button", { name: "切换接管方式" })).toBeVisible();
  });

  it("shows backend recovery conflict without offering an unsafe overwrite retry", async () => {
    api.takeoverView.mockResolvedValue(
      takeoverView({
        recovery: {
          state: "conflict",
          can_retry: false,
          detail: "第三方设置已保留",
        },
      })
    );
    await open("takeover");
    expect(await screen.findByText("第三方设置已保留")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "重试恢复" })).toBeNull();
    expect(screen.getByRole("button", { name: "检查恢复状态" })).toBeVisible();
  });

  it("synchronizes the active unified mode to app policy and connection pages", async () => {
    api.takeoverView.mockResolvedValue(
      takeoverView({
        active_mode: "transparent",
        configured_mode: "transparent",
        modes: { transparent: { state: "active", available: true } },
        recovery: { state: "ready", can_retry: false },
      })
    );
    const first = open("apps");
    const header = await screen.findByRole("link", {
      name: /代理服务运行中/,
    });
    expect(header).toHaveTextContent(/智能应用代理/);
    first.unmount();
    open("connections");
    const link = await screen.findByRole("link", {
      name: /代理服务运行中/,
    });
    expect(link).toHaveTextContent(/智能应用代理/);
  });

  it("pauses a saved takeover selection when the proxy service stops", async () => {
    api.takeoverView.mockResolvedValue(
      takeoverView({
        active_mode: "none",
        configured_mode: "transparent",
        proxy_service: { running: false, state: "disabled", listen: null },
        modes: { transparent: { state: "service_stopped", available: true } },
      })
    );
    await open("takeover");
    expect(
      await screen.findByRole("radio", { name: "智能应用代理" })
    ).toBeChecked();
    expect(await screen.findByText("已保存选择，尚未启用")).toBeInTheDocument();
    expect(screen.getAllByText("代理服务已停止").length).toBeGreaterThan(0);
    expect(
      screen.getByRole("button", { name: "启用接管" })
    ).toBeInTheDocument();
    expect(api.applyTakeoverMode).not.toHaveBeenCalled();
  });
});

describe("Proxy workspace", () => {
  it("probes nodes, persists favorites, adds nodes and forces system proxy takeover", async () => {
    const prof = profile();
    api.proxyCenter.mockResolvedValue(
      proxyCenter(prof, {
        system_proxy: systemProxy({
          state: "occupied",
          detail: "被 127.0.0.1:7898 占用",
        }),
      })
    );
    api.takeoverView.mockResolvedValue(
      takeoverView({
        configured_mode: "system_proxy",
        modes: {
          system_proxy: {
            state: "conflict",
            available: false,
            raw_state: "occupied",
            detail: "被 127.0.0.1:7898 占用",
          },
        },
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

    fireEvent.click(within(tokyoRow).getByRole("button", { name: "收藏" }));
    await waitFor(() => expect(api.saveProfile).toHaveBeenCalled());
    const saved = last(api.saveProfile.mock.calls)[0] as ReturnType<
      typeof profile
    >;
    expect(saved.nodes.find((n) => n.id === "node_tokyo")?.favorite).toBe(true);

    expect(screen.queryByRole("button", { name: "强制接管" })).toBeNull();
    fireEvent.click(screen.getByRole("link", { name: "接管方式" }));
    fireEvent.click(await screen.findByRole("button", { name: "强制接管" }));
    expect(api.setSystemProxy).not.toHaveBeenCalled();
    fireEvent.click(
      within(screen.getByRole("dialog")).getByRole("button", {
        name: "确认接管",
      })
    );
    await waitFor(() =>
      expect(api.applyTakeoverMode).toHaveBeenCalledWith("system_proxy", true)
    );
    expect(api.setSystemProxy).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("link", { name: "默认出口" }));
    fireEvent.click(await screen.findByRole("button", { name: "添加节点" }));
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

  it("sets the default exit from a node row without offering a destructive preset when rules exist", async () => {
    await open("proxy");
    await screen.findAllByText("Tokyo");
    const localRow = screen
      .getAllByText("Local SOCKS")
      .map((el) => el.closest("tr"))
      .find((row): row is HTMLTableRowElement => row !== null) as HTMLElement;
    fireEvent.click(
      within(localRow).getByRole("button", { name: "设为默认出口" })
    );
    await waitFor(() => expect(api.saveProfile).toHaveBeenCalled());
    const saved = last(api.saveProfile.mock.calls)[0] as ReturnType<
      typeof profile
    >;
    expect(saved.runtime.default_target).toEqual({
      kind: "outbound",
      id: "node_local",
    });
    // Imported/user rules already drive rule-based routing; the legacy
    // "enable smart routing" preset card must not replace them from the
    // default proxy page.
    expect(
      screen.queryByRole("button", { name: "启用智能分流" })
    ).not.toBeInTheDocument();
  });

  it("explains direct routing before the first import without starting the proxy", async () => {
    const empty = profile({
      nodes: [],
      groups: [],
      rules: [],
      app_policies: [],
      runtime: { ...profile().runtime, default_target: { kind: "direct" } },
    });
    api.getActiveProfile.mockResolvedValue(empty);
    api.proxyCenter.mockResolvedValue(
      proxyCenter(empty, {
        gateway: gateway({ state: "disabled", listen: null }),
        default_target_label: "DIRECT",
      })
    );
    await open("proxy");
    expect(
      await screen.findByText("启动后默认直连。导入配置无需启动代理服务。")
    ).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "导入配置" }));
    expect(screen.getByRole("dialog")).toBeVisible();
    expect(api.setConnected).not.toHaveBeenCalled();
  });

  it("keeps the subscription name from a link inside a file unless overridden", async () => {
    await open("proxy");
    fireEvent.click(await screen.findByRole("button", { name: "导入配置" }));
    const url = "https://test.invalid/sub";
    const file = new File([url], "download.txt");
    Object.defineProperty(file, "text", { value: async () => url });
    api.resolveImportInput.mockResolvedValueOnce({
      kind: "subscription",
      url,
      name: "from-link",
    });
    fireEvent.change(
      screen.getByRole("dialog").querySelector('input[type="file"]')!,
      { target: { files: [file] } }
    );
    await screen.findByDisplayValue(url);
    fireEvent.click(screen.getByText("解析并预览"));
    await screen.findByText("返回修改");
    expect(api.subscriptionPreviewNew).toHaveBeenCalledWith(url, "from-link");
  });

  it("focuses the content, keeps format help folded and only offers the current action", async () => {
    await open("proxy");
    fireEvent.click(await screen.findByRole("button", { name: "导入配置" }));
    const dialog = within(screen.getByRole("dialog"));
    const editor = dialog.getByRole("textbox", { name: /订阅 URL/ });
    expect(editor).toHaveFocus();
    expect(
      dialog.getByText("支持的格式").closest("details")
    ).not.toHaveAttribute("open");
    expect(dialog.queryByText("确认导入")).toBeNull();
    expect(dialog.queryByText("清空")).toBeNull();
    const next = dialog.getByRole("button", { name: "解析并预览" });
    expect(next).toBeDisabled();
    fireEvent.change(editor, { target: { value: "proxies: []" } });
    fireEvent.click(next);
    await dialog.findByText("确认导入");
    expect(dialog.getByRole("button", { name: "返回修改" })).toHaveFocus();
    expect(dialog.queryByRole("textbox")).toBeNull();
    expect(dialog.queryByText("解析并预览")).toBeNull();
    fireEvent.click(dialog.getByRole("button", { name: "返回修改" }));
    expect(dialog.getByDisplayValue("proxies: []")).toHaveFocus();
    expect(dialog.queryByText("确认导入")).toBeNull();
    fireEvent.click(dialog.getByText("清空"));
    expect(dialog.getByRole("button", { name: "解析并预览" })).toBeDisabled();
    expect(api.importClashConfirm).not.toHaveBeenCalled();
  });

  it("ignores stale previews and drops private input when the dialog closes", async () => {
    let resolve!: (
      value: Awaited<ReturnType<typeof api.resolveImportInput>>
    ) => void;
    api.resolveImportInput.mockImplementationOnce(
      () =>
        new Promise((done) => {
          resolve = done;
        })
    );
    await open("proxy");
    const launch = await screen.findByRole("button", { name: "导入配置" });
    fireEvent.click(launch);
    const dialog = within(screen.getByRole("dialog"));
    fireEvent.change(dialog.getByRole("textbox", { name: /订阅 URL/ }), {
      target: { value: "https://test.invalid/private" },
    });
    const next = dialog.getByRole("button", { name: "解析并预览" });
    fireEvent.click(next);
    expect(next).toBeDisabled();
    fireEvent.click(dialog.getByText("取消"));
    fireEvent.click(launch);
    await act(async () =>
      resolve({ kind: "subscription", url: "https://test.invalid/private" })
    );
    expect(screen.getByRole("textbox", { name: /订阅 URL/ })).toHaveValue("");
    expect(api.subscriptionPreviewNew).not.toHaveBeenCalled();
  });

  it("shows read and parse failures inline, allowing a fresh preview", async () => {
    await open("proxy");
    fireEvent.click(await screen.findByRole("button", { name: "导入配置" }));
    const dialog = screen.getByRole("dialog");
    const input = dialog.querySelector('input[type="file"]')!;
    const file = new File(["test"], "test.yaml");
    Object.defineProperty(file, "text", { value: async () => "proxies: []" });
    fireEvent.change(input, { target: { files: [file] } });
    await within(dialog).findByDisplayValue("proxies: []");
    api.resolveImportInput.mockRejectedValueOnce(new Error("格式错误"));
    fireEvent.click(within(dialog).getByText("解析并预览"));
    expect(await within(dialog).findByText("格式错误")).toBeVisible();
    fireEvent.click(within(dialog).getByText("清空"));
    expect(within(dialog).queryByText(/test.yaml/)).toBeNull();
    expect(within(dialog).queryByText("格式错误")).toBeNull();
    const bad = new File(["x"], "bad.txt");
    Object.defineProperty(bad, "text", {
      value: async () => {
        throw new Error("read error");
      },
    });
    fireEvent.change(input, { target: { files: [bad] } });
    expect(await within(dialog).findByText(/无法读取文件/)).toBeVisible();
    fireEvent.change(
      within(dialog).getByRole("textbox", { name: /订阅 URL/ }),
      { target: { value: "proxies: []" } }
    );
    fireEvent.click(within(dialog).getByText("解析并预览"));
    expect(await within(dialog).findByText("确认导入")).toBeVisible();
  });

  it("uses the same import flow for new subscriptions without stacking dialogs", async () => {
    await open("subscriptions");
    fireEvent.click(await screen.findByRole("button", { name: "添加订阅" }));
    const dialog = within(screen.getByRole("dialog"));
    expect(dialog.getByRole("button", { name: "选择文件" })).toBeVisible();
    expect(dialog.getByRole("button", { name: "识别二维码" })).toBeVisible();
    const url = "https://test.invalid/sub";
    api.resolveImportInput.mockResolvedValueOnce({
      kind: "subscription",
      url,
      name: "from-link",
    });
    fireEvent.change(dialog.getByRole("textbox", { name: /订阅 URL/ }), {
      target: { value: url },
    });
    fireEvent.change(dialog.getByRole("textbox", { name: "名称（可选）" }), {
      target: { value: " 我的订阅 " },
    });
    fireEvent.click(dialog.getByText("解析并预览"));
    await screen.findByText("返回修改");
    expect(api.subscriptionPreviewNew).toHaveBeenCalledWith(url, "我的订阅");
    expect(screen.getAllByRole("dialog")).toHaveLength(1);
    fireEvent.click(screen.getByText("返回修改"));
    expect(screen.getByDisplayValue(url)).toHaveFocus();
    expect(screen.getByRole("textbox", { name: "名称（可选）" })).toHaveValue(
      " 我的订阅 "
    );
    expect(api.subscriptionConfirm).not.toHaveBeenCalled();
  });

  it("previews Clash import, shows compatibility issues, and asks before confirming", async () => {
    await open("proxy");
    await screen.findAllByText("Tokyo");
    fireEvent.click(screen.getByRole("button", { name: "导入配置" }));
    const dialog = screen.getByRole("dialog", { name: "导入订阅或配置" });
    fireEvent.change(
      within(dialog).getAllByLabelText(
        "订阅 URL、Outline Access Key、导入链接、节点链接或 Clash YAML"
      )[0],
      {
        target: { value: "proxies:\n  - name: A\n    type: vmess" },
      }
    );
    fireEvent.click(within(dialog).getByRole("button", { name: "解析并预览" }));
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
    expect(await screen.findByText("导入成功")).toBeVisible();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("confirms subscription refresh separately from a new import", async () => {
    api.proxyCenter.mockResolvedValue(
      proxyCenter(profile(), {
        subscriptions: [
          {
            id: "sub_1",
            name: "Sub",
            source_label: "example",
            enabled: true,
            auto_refresh: false,
            refresh_interval_hours: 24,
            updated_at_ms: 1,
            node_count: 3,
            available_count: 3,
            unsupported_nodes: 0,
          },
        ],
      })
    );
    await open("subscriptions");
    fireEvent.click(await screen.findByRole("button", { name: "更新订阅" }));
    const dialog = within(
      await screen.findByRole("dialog", { name: "确认应用订阅更新？" })
    );
    expect(api.subscriptionPreviewRefresh).toHaveBeenCalledWith("sub_1");
    expect(dialog.queryByText("返回修改")).toBeNull();
    expect(api.subscriptionConfirm).not.toHaveBeenCalled();
    fireEvent.click(dialog.getByRole("button", { name: "确认" }));
    await waitFor(() =>
      expect(api.subscriptionConfirm).toHaveBeenCalledWith("plan_2")
    );
    expect(await screen.findByText("订阅已更新")).toBeVisible();
  });

  it("previews a dynamic Outline Access Key via the dedicated Outline flow", async () => {
    await open("proxy");
    await screen.findAllByText("Tokyo");
    api.resolveImportInput.mockResolvedValueOnce({
      kind: "outline_dynamic",
      url: "https://keys.example.com/config.json",
      name: "Team Outline",
    });
    fireEvent.click(screen.getByRole("button", { name: "导入配置" }));
    const dialog = screen.getByRole("dialog", { name: "导入订阅或配置" });
    fireEvent.change(
      within(dialog).getAllByLabelText(
        "订阅 URL、Outline Access Key、导入链接、节点链接或 Clash YAML"
      )[0],
      {
        target: {
          value: "ssconf://keys.example.com/config.json#Team%20Outline",
        },
      }
    );
    fireEvent.click(within(dialog).getByRole("button", { name: "解析并预览" }));
    await waitFor(() =>
      expect(api.outlinePreviewNew).toHaveBeenCalledWith(
        "https://keys.example.com/config.json",
        "Team Outline"
      )
    );
    const planDialog = await screen.findByRole("dialog", {
      name: "订阅预览",
    });
    expect(
      within(planDialog).getByText("Outline · keys.example.com")
    ).toBeInTheDocument();
  });

  it("lists the nodes, groups, rules and default exit that will take effect in the import preview", async () => {
    const prof = profile();
    const previewProfile = {
      ...prof,
      id: "profile_import",
      name: "导入预览",
      nodes: [
        {
          ...prof.nodes[0],
          id: "n1",
          label: "节点 A",
          protocol: "http",
          host: "127.0.0.1",
          port: 18080,
          secret_ref: null,
          tls_sni: null,
        },
        {
          ...prof.nodes[1],
          id: "n2",
          label: "节点 B",
          protocol: "http",
          host: "127.0.0.1",
          port: 18081,
          secret_ref: null,
        },
      ],
      groups: [
        {
          ...prof.groups[0],
          id: "g1",
          name: "自动选择",
          group_type: "select" as const,
          members: ["n1", "n2"],
          selected: "n1",
        },
      ],
      rules: [
        {
          id: "r1",
          kind: "domain_suffix",
          value: "baidu.com",
          target: { kind: "direct" as const },
          enabled: true,
        },
        {
          id: "r2",
          kind: "rule_set",
          value: "builtin_cn_domains",
          target: { kind: "direct" as const },
          enabled: true,
        },
        {
          id: "r3",
          kind: "rule_set",
          value: "builtin_cn_cidr",
          target: { kind: "direct" as const },
          enabled: true,
        },
      ],
      runtime: {
        ...prof.runtime,
        mode: "rule" as const,
        default_target: { kind: "outbound" as const, id: "n2" },
      },
    };
    api.importClashPreview.mockResolvedValue({
      preview_id: "clash_1",
      can_confirm: true,
      secret_count: 0,
      profile: previewProfile,
      report: {
        source: "clash",
        issues: [
          {
            severity: "info",
            code: "proxy_behavior_difference",
            field: "proxies[0].type",
            message:
              "节点 节点 A：Clash http 映射为 HTTP CONNECT 隧道（不支持 absolute-form 明文转发）",
          },
          {
            severity: "info",
            code: "proxy_behavior_difference",
            field: "proxies[1].type",
            message:
              "节点 节点 B：Clash http 映射为 HTTP CONNECT 隧道（不支持 absolute-form 明文转发）",
          },
          {
            severity: "warning",
            code: "proxy_unsupported_protocol",
            field: "proxies[2].type",
            message: "节点 不支持的 VMess：协议 vmess 在 M1 不支持，未导入",
          },
          {
            severity: "warning",
            code: "proxy_provider_ignored",
            field: "proxy-providers",
            message:
              "已识别 proxy-providers，但 M1 不会自动拉取或执行外部提供者；其节点未导入",
          },
          {
            severity: "info",
            code: "metadata_only",
            field: "allow-lan",
            message: "allow-lan 已转换：LAN 代理默认关闭，不随导入启用",
          },
        ],
        converted_nodes: 2,
        converted_groups: 1,
        converted_rules: 3,
        unsupported_nodes: ["不支持的 VMess"],
        unsupported_sections: ["proxy-providers:sub1"],
      },
      blocking_issues: [],
    });
    await open("proxy");
    await screen.findAllByText("Tokyo");
    fireEvent.click(screen.getByRole("button", { name: "导入配置" }));
    const dialog = screen.getByRole("dialog", { name: "导入订阅或配置" });
    fireEvent.change(
      within(dialog).getAllByLabelText(
        "订阅 URL、Outline Access Key、导入链接、节点链接或 Clash YAML"
      )[0],
      {
        target: { value: "proxies:\n  - name: 节点 A" },
      }
    );
    fireEvent.click(within(dialog).getByRole("button", { name: "解析并预览" }));
    expect(
      await within(dialog).findByText("可生效的节点（2）")
    ).toBeInTheDocument();
    expect(
      within(dialog).getByText("可生效的规则（3）").closest("details")
    ).not.toHaveAttribute("open");
    expect(within(dialog).getByText("节点 A")).toBeInTheDocument();
    expect(within(dialog).getByText(/127\.0\.0\.1:18080/)).toBeInTheDocument();
    expect(within(dialog).getByText("可生效的策略组（1）")).toBeInTheDocument();
    expect(within(dialog).getByText(/自动选择/)).toBeInTheDocument();
    expect(within(dialog).getByText("可生效的规则（3）")).toBeInTheDocument();
    expect(within(dialog).getByText(/DOMAIN-SUFFIX/)).toBeInTheDocument();
    expect(within(dialog).getByText(/国内域名/)).toBeInTheDocument();
    expect(
      within(dialog).getByText(/默认出口（MATCH）.*节点 B/)
    ).toBeInTheDocument();
    expect(within(dialog).getByText("需先处理的警告（2）")).toBeInTheDocument();
    expect(
      within(dialog).getAllByText(/不支持的 VMess/).length
    ).toBeGreaterThan(0);
    expect(within(dialog).getByText("未导入的配置段（1）")).toBeInTheDocument();
    expect(
      within(dialog).getByText("proxy-providers:sub1")
    ).toBeInTheDocument();
    expect(
      within(dialog).getByText("已转换但行为不同（2）")
    ).toBeInTheDocument();
    expect(within(dialog).getByText("仅保留元数据（1）")).toBeInTheDocument();
  });

  it("shows truthful unavailable states and keeps idle recovery and empty entry points quiet", async () => {
    api.proxyCenter.mockResolvedValue(
      proxyCenter(profile(), {
        app_ingresses: [],
        system_proxy: systemProxy({
          state: "occupied",
          detail: "其他应用已占用，接管会覆盖原设置",
        }),
      })
    );
    api.takeoverView.mockResolvedValue(
      takeoverView({
        configured_mode: "system_proxy",
        modes: {
          system_proxy: {
            state: "conflict",
            available: false,
            raw_state: "occupied",
            detail: "其他应用已占用，接管会覆盖原设置",
          },
          transparent: {
            state: "unsupported_build",
            available: false,
          },
          tun: {
            state: "not_installed",
            available: false,
            installable: false,
            helper_state: "not_installed",
            bundled_present: false,
            installed_present: false,
          },
        },
      })
    );
    await open("takeover");
    expect(await screen.findByText(/接管会覆盖原设置/)).toBeVisible();
    expect(screen.getByRole("button", { name: "强制接管" })).toBeVisible();
    expect(screen.queryByText("网络恢复保护")).toBeNull();
    expect(screen.queryByText(/应用代理入口 0/)).toBeNull();
    expect(
      screen.getAllByText("当前构建未内置系统扩展").length
    ).toBeGreaterThan(0);
    expect(screen.getAllByText("未安装").length).toBeGreaterThan(0);
    expect(screen.queryByText(/请先.*本地代理/)).toBeNull();
    fireEvent.click(screen.getByRole("radio", { name: "智能应用代理" }));
    expect(
      screen.getByText(
        "当前构建没有内置透明代理系统扩展，无法启用智能应用代理。"
      )
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "启用接管" })).toBeNull();
  });

  it("shows network recovery state from the backend and retries a pending restore", async () => {
    api.takeoverView.mockResolvedValue(
      takeoverView({
        recovery: {
          state: "failed",
          can_retry: true,
          detail: "上次退出未恢复系统代理",
        },
      })
    );
    api.retryRecovery.mockResolvedValue(
      takeoverView({ recovery: { state: "done", can_retry: false } })
    );
    await open("proxy");
    expect(await screen.findByText("网络恢复保护")).toBeInTheDocument();
    expect(screen.getByText("恢复失败")).toBeInTheDocument();
    expect(screen.getByText("上次退出未恢复系统代理")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "重试恢复" }));
    await waitFor(() => expect(api.retryRecovery).toHaveBeenCalled());
    expect(api.setSystemProxy).not.toHaveBeenCalled();
  });

  it("reports recovery protection as ready while the system proxy is owned", async () => {
    api.takeoverView.mockResolvedValue(
      takeoverView({
        active_mode: "system_proxy",
        configured_mode: "system_proxy",
        modes: {
          system_proxy: {
            state: "active",
            available: true,
            raw_state: "active",
          },
        },
        recovery: { state: "ready", can_retry: false },
      })
    );
    await open("proxy");
    expect(await screen.findByText("网络恢复保护")).toBeInTheDocument();
    expect(screen.getAllByText("就绪").length).toBeGreaterThan(0);
    expect(
      screen.queryByRole("button", { name: "重试恢复" })
    ).not.toBeInTheDocument();
  });
});

describe("Apps workspace", () => {
  it("opens the exact app policy with the planned and verified routes together", async () => {
    await open("apps?app=bundle%3Acom.example.browser");
    const inspector = await screen.findByRole("complementary", {
      name: "Browser",
    });
    expect(inspector).toHaveTextContent("配置策略");
    expect(inspector).toHaveTextContent("最近连接经 Tokyo 收发数据");
    expect(inspector).toHaveTextContent("实际出口");
    expect(
      within(inspector).getByRole("link", { name: /进程/ })
    ).toHaveAttribute(
      "href",
      "/network/processes?app=bundle%3Acom.example.browser"
    );
  });

  it("keeps earlier two-way traffic separate from the newest failure", async () => {
    const view = appsView();
    const latest = view.policies[0].last_connection!;
    latest.id++;
    latest.status = "failed";
    latest.failure_category = "upstream_timeout";
    api.appsView.mockResolvedValue(view);
    await open("apps?app=bundle%3Acom.example.browser");
    const inspector = await screen.findByRole("complementary", {
      name: "Browser",
    });
    expect(inspector).toHaveTextContent("连接失败");
    expect(inspector).toHaveTextContent("此前双向连接");
    expect(inspector).not.toHaveTextContent("实际出口");
    expect(inspector).toHaveTextContent("暂无可验证的连接");
  });

  it.each([
    ["active", 0, 0],
    ["active", 8, 0],
    ["closed", 0, 8],
  ] as const)(
    "keeps %s connections with %i up and %i down unverified",
    async (status, upload_bytes, download_bytes) => {
      const view = appsView();
      const last = view.policies[0].last_connection!;
      Object.assign(last, { status, upload_bytes, download_bytes });
      view.policies[0].last_success = last;
      api.appsView.mockResolvedValue(view);
      await open("apps?app=bundle%3Acom.example.browser");
      const inspector = await screen.findByRole("complementary", {
        name: "Browser",
      });
      expect(inspector).toHaveTextContent("未见双向流量");
      expect(inspector).not.toHaveTextContent("实际出口");
      expect(inspector).not.toHaveTextContent("此前双向连接");
      expect(inspector).not.toHaveTextContent("最近连接经 Tokyo 收发数据");
      expect(inspector).toHaveTextContent("暂无可验证的连接");
    }
  );

  it.each([
    ["connecting", 0, 0],
    ["closed", 8, 8],
    ["active", 0, 0],
    ["active", 8, 0],
    ["active", 0, 8],
  ] as const)(
    "hides pre-change %s exits with %i up and %i down",
    async (status, upload_bytes, download_bytes) => {
      const prof = profile();
      prof.app_policies[0].updated_at_ms = 3;
      api.getActiveProfile.mockResolvedValue(prof);
      const view = appsView();
      view.policies[0].updated_at_ms = 3;
      Object.assign(view.policies[0].last_connection!, {
        status,
        upload_bytes,
        download_bytes,
        outbound_label: "Earlier",
      });
      api.appsView.mockResolvedValue(view);
      await open("apps?app=bundle%3Acom.example.browser");
      const inspector = await screen.findByRole("complementary", {
        name: "Browser",
      });
      expect(screen.queryByText(/旧连接仍走/)).toBeNull();
      expect(inspector).not.toHaveTextContent("实际出口");
      expect(inspector).not.toHaveTextContent("Earlier");
      expect(inspector).toHaveTextContent("暂无可验证的连接");
    }
  );

  it("flags two-way traffic observed under a block policy", async () => {
    const prof = profile();
    prof.app_policies[0].mode = "block";
    prof.app_policies[0].target = null;
    api.getActiveProfile.mockResolvedValue(prof);
    const view = appsView();
    view.policies[0].mode = "block";
    api.appsView.mockResolvedValue(view);
    await open("apps?app=bundle%3Acom.example.browser");
    const inspector = await screen.findByRole("complementary", {
      name: "Browser",
    });
    expect(inspector).toHaveTextContent("最近连接未被阻止");
    expect(inspector).toHaveTextContent("Tokyo");
    expect(inspector).not.toHaveTextContent("暂无可验证的连接");
  });

  it.each([
    ["failed", "proxy_unreachable", "连接失败"],
    ["rejected", "proxy_rejected", "连接失败"],
    ["rejected", "rule_rejected", "最近连接被规则阻止"],
  ] as const)(
    "distinguishes block evidence from %s / %s",
    async (status, failure_category, expected) => {
      const prof = profile();
      prof.app_policies[0].mode = "block";
      prof.app_policies[0].target = null;
      api.getActiveProfile.mockResolvedValue(prof);
      const view = appsView();
      view.policies[0].mode = "block";
      view.policies[0].last_success = null;
      Object.assign(view.policies[0].last_connection!, {
        status,
        failure_category,
        upload_bytes: 0,
        download_bytes: 0,
      });
      api.appsView.mockResolvedValue(view);
      await open("apps");
      const row = (await screen.findByText("Browser")).closest(
        "tr"
      ) as HTMLElement;
      expect(row).toHaveTextContent(expected);
      if (status === "failed" || failure_category !== "rule_rejected") {
        expect(row).not.toHaveTextContent("最近连接被规则阻止");
      }
    }
  );

  it("shows policy status honestly, allows picking an installed app, and saves a policy", async () => {
    await open("apps");
    expect(await screen.findByText("Browser")).toBeInTheDocument();
    expect(screen.getByText("Safari")).toBeInTheDocument();
    expect(
      screen.getByText("仅接入专用代理入口的应用受策略控制")
    ).toBeInTheDocument();
    expect(
      screen.getAllByText("最近连接经 Tokyo 收发数据").length
    ).toBeGreaterThan(0);

    // Change Safari's policy directly from the row select.
    const safariRow = screen.getByText("Safari").closest("tr") as HTMLElement;
    fireEvent.change(within(safariRow).getByLabelText("网络策略"), {
      target: { value: "direct" },
    });
    await waitFor(() => expect(api.saveProfile).toHaveBeenCalled());
    const saved = last(api.saveProfile.mock.calls)[0] as ReturnType<
      typeof profile
    >;
    const added = saved.app_policies.find(
      (p) => p.identity_key === "bundle:com.example.safari"
    );
    expect(added?.mode).toBe("direct");
    expect(added?.label).toBe("Safari");
  });

  it("disconnects all active connections of a policy app in one action", async () => {
    const view = appsView();
    view.policies[0].active_connections = 2;
    api.appsView.mockResolvedValue(view);
    api.disconnectAppConnections.mockResolvedValue(2);
    await open("apps");
    fireEvent.click(await screen.findByText("Browser"));
    const inspector = await screen.findByRole("complementary", {
      name: "Browser",
    });
    fireEvent.click(
      within(inspector).getByRole("button", { name: "断开全部连接" })
    );
    await waitFor(() =>
      expect(api.disconnectAppConnections).toHaveBeenCalledWith(
        "bundle:com.example.browser"
      )
    );
  });

  it("shows quota and launch env in the inspector and edits a fixed policy", async () => {
    await open("apps");
    fireEvent.click(await screen.findByText("Browser"));
    const inspector = await screen.findByRole("complementary", {
      name: "Browser",
    });
    expect(
      within(inspector).getByText(/配额 10\.0 MB \/ 100 MB/)
    ).toBeInTheDocument();
    expect(
      within(inspector).getByText(/HTTP_PROXY=http:\/\/127\.0\.0\.1:40001/)
    ).toBeInTheDocument();
    expect(within(inspector).getByText(/让应用使用该入口/)).toBeInTheDocument();
    expect(
      within(inspector).queryByText(/127\.0\.0\.1:127\.0\.0\.1:/)
    ).toBeNull();

    fireEvent.click(within(inspector).getByRole("button", { name: "编辑" }));
    const dialog = screen.getByRole("dialog", { name: "编辑" });
    expect(
      within(dialog).getByDisplayValue("com.example.browser")
    ).toBeInTheDocument();
    fireEvent.change(within(dialog).getByLabelText("显示名称"), {
      target: { value: "Safari Browser" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "保存" }));
    await waitFor(() => expect(api.saveProfile).toHaveBeenCalled());
    const saved = last(api.saveProfile.mock.calls)[0] as ReturnType<
      typeof profile
    >;
    const pinned = saved.app_policies.find((p) => p.id === "app_1");
    expect(pinned?.label).toBe("Safari Browser");
    expect(pinned?.mode).toBe("fixed");
    expect(pinned?.target).toEqual({ kind: "outbound", id: "node_tokyo" });
  });

  it("creates a policy by picking from installed applications", async () => {
    await open("apps");
    fireEvent.click(
      await screen.findByRole("button", { name: "添加应用策略" })
    );
    const dialog = screen.getByRole("dialog", { name: "添加应用策略" });
    fireEvent.click(within(dialog).getByText("Notes"));
    expect(
      within(dialog).getByDisplayValue("com.example.notes")
    ).toBeInTheDocument();
    fireEvent.change(within(dialog).getByLabelText("网络策略"), {
      target: { value: "block" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "保存" }));
    await waitFor(() => expect(api.saveProfile).toHaveBeenCalled());
    const saved = last(api.saveProfile.mock.calls)[0] as ReturnType<
      typeof profile
    >;
    const policy = saved.app_policies.find(
      (p) => p.identity_key === "bundle:com.example.notes"
    );
    expect(policy?.mode).toBe("block");
    expect(policy?.label).toBe("Notes");
  });
  it("shows policy state from real connections and honest next steps per app", async () => {
    const base = appsView();
    const prof = profile();
    const p0 = base.policies[0];
    const policyView = (
      id: string,
      identity: string,
      label: string,
      mode: string,
      over: Record<string, unknown> = {}
    ) => ({
      ...p0,
      id,
      identity_key: identity,
      label,
      mode,
      status: "configured",
      listen: "127.0.0.1:40100",
      planned_listen: "127.0.0.1:40100",
      accepted: 0,
      active_connections: 0,
      quota: {
        quota_bytes: null,
        period: null,
        used_bytes: 0,
        period_start_ms: 0,
        exceeded: false,
      },
      launch_env: "export HTTP_PROXY=http://127.0.0.1:40100",
      created_at_ms: 100,
      updated_at_ms: 500,
      last_connection: null,
      ...over,
    });
    const connection = (over: Record<string, unknown> = {}) => ({
      id: 21,
      status: "closed",
      protocol: "http_connect",
      target_host: "example.com",
      target_port: 443,
      rule_label: "默认规则",
      outbound_label: "Tokyo",
      outbound_kind: "trojan",
      app_name: "curl",
      upload_bytes: 10,
      download_bytes: 20,
      started_at_ms: 600,
      ended_at_ms: 650,
      duration_ms: 50,
      failure_category: null,
      failure_message: null,
      disconnectable: false,
      ...over,
    });
    const policies = [
      {
        ...p0,
        updated_at_ms: 100,
        last_connection: connection({
          id: 9,
          status: "active",
          target_host: "api.example.com",
          started_at_ms: 200,
          ended_at_ms: null,
        }),
      },
      policyView("app_safari", "bundle:com.example.safari", "Safari", "smart", {
        updated_at_ms: 500,
        last_connection: connection({
          id: 24,
          status: "active",
          app_name: "Safari",
          started_at_ms: 450,
          ended_at_ms: null,
        }),
      }),
      policyView("app_notes", "bundle:com.example.notes", "Notes", "fixed", {
        updated_at_ms: 500,
        last_connection: connection({
          id: 25,
          status: "failed",
          app_name: "Notes",
          started_at_ms: 600,
          ended_at_ms: 610,
          failure_category: "proxy_unreachable",
          failure_message: "节点不可达",
        }),
      }),
      policyView("app_mixed", "bundle:com.example.mixed", "Mixed", "fixed", {
        updated_at_ms: 500,
        last_connection: connection({
          id: 26,
          status: "failed",
          app_name: "Mixed",
          started_at_ms: 700,
          failure_category: "upstream_timeout",
          failure_message: "proxy response timed out",
        }),
        last_success: connection({
          id: 27,
          status: "closed",
          app_name: "Mixed",
          started_at_ms: 600,
        }),
      }),
      policyView("app_legacy", "name:legacy", "Legacy", "fixed", {
        status: "unavailable",
        updated_at_ms: 500,
      }),
    ];
    prof.app_policies = policies.map((pv) => ({
      ...prof.app_policies[0],
      id: pv.id,
      identity_key: pv.identity_key,
      label: pv.label,
      mode: pv.mode as ReturnType<
        typeof profile
      >["app_policies"][number]["mode"],
      target:
        pv.mode === "fixed"
          ? ({ kind: "outbound", id: "node_tokyo" } as const)
          : null,
      created_at_ms: pv.created_at_ms,
      updated_at_ms: pv.updated_at_ms,
    }));
    api.getActiveProfile.mockResolvedValue(prof);
    api.appsView.mockResolvedValue({ ...base, policies });
    api.installedApps.mockResolvedValue([
      {
        identity_key: "bundle:com.example.notes",
        label: "Notes",
        bundle_id: "com.example.notes",
        path: "/Applications/Notes.app/Contents/MacOS/Notes",
        bundle_path: "/Applications/Notes.app",
      },
      {
        identity_key: "bundle:com.example.fresh",
        label: "Fresh",
        bundle_id: "com.example.fresh",
        path: "/Applications/Fresh.app/Contents/MacOS/Fresh",
        bundle_path: "/Applications/Fresh.app",
      },
    ]);

    await open("apps");
    const browserRow = (await screen.findByText("Browser")).closest(
      "tr"
    ) as HTMLElement;
    expect(
      screen.getByRole("columnheader", { name: "实际状态" })
    ).toBeInTheDocument();
    expect(
      screen.getByRole("columnheader", { name: "下一步" })
    ).toBeInTheDocument();
    expect(
      within(browserRow).getByText("最近连接经 Tokyo 收发数据")
    ).toBeInTheDocument();
    const connectionLink = within(browserRow).getByRole("link", {
      name: /连接记录/,
    });
    expect(
      decodeURIComponent(connectionLink.getAttribute("href") ?? "")
    ).toContain("app=bundle:com.example.browser");

    const safariRow = screen.getByText("Safari").closest("tr") as HTMLElement;
    expect(within(safariRow).getByText("等待首个请求")).toBeInTheDocument();
    expect(within(safariRow).getByText(/旧连接仍走 Tokyo/)).toBeInTheDocument();
    expect(within(safariRow).getByText(/应用运行中/)).toBeInTheDocument();
    expect(
      within(safariRow).queryByText("最近连接经 Tokyo 收发数据")
    ).toBeNull();
    const safariSelect = within(safariRow).getByLabelText(
      "网络策略"
    ) as HTMLSelectElement;
    for (const label of ["直连", "固定出口", "智能分流", "阻止"]) {
      expect(
        within(safariSelect).getByRole("option", { name: label })
      ).toBeInTheDocument();
    }

    const notesRow = screen.getByText("Notes").closest("tr") as HTMLElement;
    expect(within(notesRow).getByText("连接失败")).toBeInTheDocument();
    expect(within(notesRow).getByText(/查看失败原因/)).toBeInTheDocument();

    // The latest failure takes priority but earlier traffic remains available as history.
    const mixedRow = screen.getByText("Mixed").closest("tr") as HTMLElement;
    expect(mixedRow).toHaveTextContent("连接失败");
    expect(mixedRow).not.toHaveTextContent("最近连接经 Tokyo 收发数据");
    fireEvent.click(within(mixedRow).getByText("Mixed"));
    const details = await screen.findByRole("complementary", { name: "Mixed" });
    expect(details).toHaveTextContent("连接失败");
    expect(details).toHaveTextContent("此前双向连接");
    expect(details).toHaveTextContent("Tokyo");

    const legacyRow = screen.getByText("Legacy").closest("tr") as HTMLElement;
    expect(
      within(legacyRow).getAllByText("当前接入方式不支持").length
    ).toBeGreaterThan(0);

    fireEvent.click(screen.getByRole("button", { name: "全部应用" }));
    const freshRow = (await screen.findByText("Fresh")).closest(
      "tr"
    ) as HTMLElement;
    expect(within(freshRow).getByText("未纳入代理")).toBeInTheDocument();
    expect(
      within(freshRow).getByRole("button", { name: "查看代理设置" })
    ).toBeInTheDocument();
    // Fresh has no dedicated ingress yet, so there is no fake "launch" action.
    expect(
      within(freshRow).queryByRole("button", { name: /通过 MuxLayer 启动/ })
    ).toBeNull();
  });

  it("keeps system observations separate from verified proxy routes", async () => {
    const base = appsView();
    api.appsView.mockResolvedValue({
      ...base,
      policies: [],
      observed_apps: [
        {
          app_key: "bundle:com.openai.codex",
          label: "ChatGPT",
          active_connections: 3,
          connections: 5,
          upload_bytes: 1200,
          download_bytes: 3400,
          pids: [62146, 62206, 62842],
          controllable: false,
        },
      ],
    });
    await open("apps");
    const row = (await screen.findByText("ChatGPT")).closest(
      "tr"
    ) as HTMLElement;
    expect(within(row).getByText("已观测 · 出口未知")).toBeInTheDocument();
    expect(within(row).queryByText("未纳入代理")).toBeNull();
    expect(within(row).queryByText(/查看连接以核对实际路径/)).toBeNull();
    const processLink = within(row).getByRole("link", { name: /进程/ });
    expect(
      decodeURIComponent(processLink.getAttribute("href") ?? "")
    ).toContain("app=bundle:com.openai.codex");
    fireEvent.click(screen.getByRole("button", { name: "运行中" }));
    expect(screen.getByText("ChatGPT")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "已配置策略" }));
    expect(screen.queryByText("ChatGPT")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "已观测与策略" }));
    fireEvent.click(screen.getByText("ChatGPT"));
    const inspector = await screen.findByRole("complementary", {
      name: "ChatGPT",
    });
    expect(within(inspector).getByText(/没有独立应用策略/)).toBeInTheDocument();
    expect(inspector).not.toHaveTextContent("经由系统代理");
    expect(inspector).toHaveTextContent("查看连接以核对实际路径");
  });
});

describe("Connections workspace", () => {
  it("filters PID and app links by identity rather than substring or target port", async () => {
    const view = connectionsView();
    view.gateway.connections[0].process_pid = 4321;
    view.gateway.connections.push({
      ...view.gateway.connections[0],
      id: 99,
      process_pid: 14321,
      app_key: "bundle:com.example.browser.beta",
      target_host: "unrelated.test",
      target_port: 4321,
    });
    api.connectionsView.mockResolvedValue(view);
    const { unmount } = await open("connections?pid=4321");
    expect(await screen.findByText("api.example.com:443")).toBeInTheDocument();
    expect(screen.getByText("93.184.216.34:443")).toBeInTheDocument();
    expect(screen.queryByText("unrelated.test:4321")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "清除关联筛选" }));
    expect(await screen.findByText("unrelated.test:4321")).toBeInTheDocument();
    unmount();
    await open("connections?app=bundle%3Acom.example.browser");
    expect(await screen.findByText("api.example.com:443")).toBeInTheDocument();
    expect(screen.queryByText("unrelated.test:4321")).toBeNull();
    expect(screen.queryByText("93.184.216.34:443")).toBeNull();
  });

  it("restores the selected record and search when returning from app policy", async () => {
    const { router } = await open("connections");
    await screen.findByText("api.example.com:443");
    fireEvent.change(screen.getByRole("textbox", { name: "搜索" }), {
      target: { value: "api.example" },
    });
    fireEvent.click(screen.getByText("api.example.com:443"));
    fireEvent.click(screen.getByRole("link", { name: /应用策略/ }));
    await screen.findByRole("complementary", { name: "Browser" });
    await act(() => router.navigate(-1));
    expect(await screen.findByRole("textbox", { name: "搜索" })).toHaveValue(
      "api.example"
    );
    expect(
      await screen.findByRole("complementary", { name: "连接详情" })
    ).toHaveTextContent("example.com");
  });

  it("retains a selected gateway record when it transitions to history", async () => {
    await open("connections");
    fireEvent.click(await screen.findByText("api.example.com:443"));
    const next = connectionsView();
    Object.assign(next.gateway.connections[0], {
      status: "closed",
      disconnectable: false,
    });
    api.connectionsView.mockResolvedValue(next);
    fireEvent.click(screen.getByRole("button", { name: "刷新" }));
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "断开" })).toBeNull()
    );
    expect(
      screen.getByRole("complementary", { name: "连接详情" })
    ).toHaveTextContent("example.com");
  });

  it("shows a unified default view, disconnects gateway rows, and marks observed rows unverified", async () => {
    await open("connections");
    expect(await screen.findByText("api.example.com:443")).toBeInTheDocument();
    expect(screen.getByText("93.184.216.34:443")).toBeInTheDocument();
    expect(screen.getAllByText("未知").length).toBeGreaterThan(0);
    expect(screen.getAllByText("仅观测").length).toBeGreaterThan(0);

    const gatewayRow = screen
      .getByText("api.example.com:443")
      .closest("tr") as HTMLElement;
    fireEvent.click(within(gatewayRow).getByRole("button", { name: "断开" }));
    await waitFor(() =>
      expect(api.disconnectConnection).toHaveBeenCalledWith(9)
    );

    fireEvent.click(screen.getByText("93.184.216.34:443"));
    expect(
      await screen.findByRole("complementary", { name: "连接详情" })
    ).toHaveTextContent(/仅观测/);
  });

  it("switches between controlled, observed, history and HTTP tabs", async () => {
    await open("connections");
    await screen.findByText("api.example.com:443");
    fireEvent.click(screen.getByRole("button", { name: /^已接管/ }));
    expect(await screen.findByText("api.example.com:443")).toBeInTheDocument();
    expect(screen.queryByText("93.184.216.34:443")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /^仅观测/ }));
    expect(await screen.findByText("93.184.216.34:443")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /^历史连接/ }));
    expect(await screen.findByText("还没有历史连接。")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("link", { name: "HTTP 请求" }));
    expect(
      await screen.findByText("https://api.example.com/v1")
    ).toBeInTheDocument();
    fireEvent.click(screen.getByText("https://api.example.com/v1"));
    expect(await screen.findByText(/Authorization:/)).toBeInTheDocument();
    expect(screen.getByText("[REDACTED]")).toBeInTheDocument();
  });

  it("shows closed gateway connections and failures in history", async () => {
    const view = connectionsView();
    view.gateway.connections.push({
      ...view.gateway.connections[0],
      id: 12,
      status: "closed",
      target_host: "old.example.com",
      disconnectable: false,
    });
    view.gateway.failures.push({
      id: 13,
      at_ms: 5,
      protocol: "https",
      target_host: "down.example.com",
      target_port: 443,
      ingress: "transparent",
      category: "proxy_unreachable",
      message: "节点不可达",
    });
    api.connectionsView.mockResolvedValue(view);
    await open("connections");
    fireEvent.click(await screen.findByRole("button", { name: /^历史连接/ }));
    expect(await screen.findByText("old.example.com:443")).toBeInTheDocument();
    expect(screen.getByText("down.example.com:443")).toBeInTheDocument();
  });

  it("filters an app's connections from a query including closed history and keeps rule details in the inspector", async () => {
    const view = connectionsView();
    view.gateway.connections.push({
      ...view.gateway.connections[0],
      id: 33,
      status: "closed",
      target_host: "old.example.com",
      target_port: 443,
      disconnectable: false,
      rule_label: "DOMAIN-SUFFIX old.example.com",
      started_at_ms: 10,
      updated_at_ms: 11,
      ended_at_ms: 12,
    });
    view.gateway.connections.push({
      ...view.gateway.connections[0],
      id: 34,
      status: "closed",
      app_policy_label: "Other",
      app_key: "bundle:com.example.other",
      ingress: "app:bundle:com.example.other",
      target_host: "other.example.com",
      disconnectable: false,
    });
    api.connectionsView.mockResolvedValue(view);
    renderPage(<NetworkCenter />, {
      path: "/network/:section",
      route: "/network/connections?q=bundle%3Acom.example.browser",
    });
    expect(await screen.findByText("old.example.com:443")).toBeInTheDocument();
    expect(screen.queryByText("other.example.com:443")).not.toBeInTheDocument();
    // Technical rule details live in the inspector, not the list row.
    expect(screen.queryByText("DOMAIN-SUFFIX old.example.com")).toBeNull();
    fireEvent.click(screen.getByText("old.example.com:443"));
    const inspector = await screen.findByRole("complementary", {
      name: "连接详情",
    });
    expect(inspector).toHaveTextContent("DOMAIN-SUFFIX old.example.com");
  });
});

describe("Processes workspace", () => {
  it("renders a dense sortable table with network filtering, apps aggregation and process tree", async () => {
    await open("processes");
    expect(await screen.findByText("Safari")).toBeInTheDocument();
    expect(screen.getByText("launchd")).toBeInTheDocument();

    fireEvent.click(screen.getByLabelText("仅有网络活动"));
    expect(screen.queryByText("launchd")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "应用聚合" }));
    expect(await screen.findByText("Safari")).toBeInTheDocument();
    expect(screen.getByText("bundle:com.example.safari")).toBeInTheDocument();
    fireEvent.click(screen.getByText("Safari"));
    expect(
      await screen.findByRole("complementary", { name: "Safari" })
    ).toHaveTextContent(/bundle:com\.example\.safari/);

    fireEvent.click(screen.getByRole("button", { name: "进程树" }));
    expect(await screen.findByText("Safari")).toBeInTheDocument();
    expect(screen.getByText(/按父子关系缩进显示/)).toBeInTheDocument();
  });

  it("protects critical processes and sends identity-revalidated TERM/KILL signals", async () => {
    await open("processes");
    await screen.findByText("launchd");

    const launchdRow = screen.getByText("launchd").closest("tr") as HTMLElement;
    fireEvent.click(
      within(launchdRow).getByRole("button", { name: "结束进程" })
    );
    let dialog = screen.getByRole("dialog");
    expect(
      within(dialog).getByRole("button", { name: "确认结束" })
    ).toBeDisabled();
    expect(within(dialog).getAllByText(/受保护/).length).toBeGreaterThan(0);
    fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));

    const safariRow = screen.getByText("Safari").closest("tr") as HTMLElement;
    fireEvent.click(
      within(safariRow).getByRole("button", { name: "结束进程" })
    );
    dialog = screen.getByRole("dialog");
    fireEvent.click(within(dialog).getByLabelText(/强制结束/));
    fireEvent.click(within(dialog).getByRole("button", { name: "确认结束" }));
    await waitFor(() =>
      expect(api.terminateProcess).toHaveBeenCalledWith({
        pid: 4321,
        expected_started_at: "Mon Dec 21 10:00:00 2026",
        expected_executable: "/Applications/Safari.app/Contents/MacOS/Safari",
        signal: "kill",
      })
    );
    expect(await screen.findByText(/进程已退出/)).toBeInTheDocument();
  });

  it("shows process detail with policy and connection jumps", async () => {
    const { router } = await open("processes");
    fireEvent.click(await screen.findByText("Safari"));
    const inspector = await screen.findByRole("complementary", {
      name: "进程详情",
    });
    expect(
      within(inspector).getByText(/--password \[REDACTED\]/)
    ).toBeInTheDocument();
    expect(
      within(inspector).getByRole("button", { name: "网络策略" })
    ).toBeInTheDocument();
    expect(
      within(inspector).getByRole("button", { name: "查看该进程连接" })
    ).toBeInTheDocument();
    fireEvent.click(
      within(inspector).getByRole("button", { name: "查看该进程连接" })
    );
    await waitFor(() => expect(router.state.location.search).toBe("?pid=4321"));
  });

  it("marks processes without an app identity instead of inventing attribution", async () => {
    api.processesView.mockResolvedValue(
      processesView({ app_keys: {}, app_labels: {} })
    );
    await open("processes");
    expect(await screen.findByText("Safari")).toBeInTheDocument();
    expect(screen.getByText("归属未知")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "应用聚合" }));
    expect(await screen.findAllByText(/归属未知/)).not.toHaveLength(0);
  });
});

describe("Rules workspace", () => {
  it("shows rule hits and built-in sets, saves global rules, and keeps AI routing in advanced", async () => {
    await open("rules");
    const rulesPanel = await screen.findByRole("region", { name: "全局规则" });
    expect(within(rulesPanel).getByText(/命中 1/)).toBeInTheDocument();
    const valueInputs = within(rulesPanel).getAllByLabelText("匹配值");
    fireEvent.change(valueInputs[0], { target: { value: "new.example" } });
    fireEvent.click(within(rulesPanel).getByRole("button", { name: "保存" }));
    await waitFor(() => expect(api.saveProfile).toHaveBeenCalled());
    let saved = last(api.saveProfile.mock.calls)[0] as ReturnType<
      typeof profile
    >;
    expect(saved.rules[0].value).toBe("new.example");

    expect(screen.getAllByText("内置规则集").length).toBeGreaterThan(0);
    expect(screen.getAllByText("国内域名").length).toBeGreaterThan(0);

    const aiSwitch = screen.getByRole("switch", {
      name: "让 Model Gateway 上游请求经网络中心 AI 入口",
    });
    const details = aiSwitch.closest("details") as HTMLElement;
    fireEvent.click(
      within(details).getByRole("switch", {
        name: "让 Model Gateway 上游请求经网络中心 AI 入口",
      })
    );
    fireEvent.click(within(details).getByRole("button", { name: "保存" }));
    await waitFor(() =>
      expect(api.saveProfile.mock.calls.length).toBeGreaterThan(1)
    );
    saved = last(api.saveProfile.mock.calls)[0] as ReturnType<typeof profile>;
    expect(saved.ai_routing.enabled).toBe(false);
  });

  it("applies the smart routing preset with a chosen proxy exit", async () => {
    await open("rules");
    fireEvent.click(
      await screen.findByRole("button", { name: "启用智能分流" })
    );
    const dialog = screen.getByRole("dialog", { name: "启用智能分流" });
    fireEvent.change(within(dialog).getByLabelText("其他流量出口"), {
      target: { value: "outbound:node_tokyo" },
    });
    fireEvent.click(within(dialog).getByRole("button", { name: "应用预设" }));
    await waitFor(() => expect(api.saveProfile).toHaveBeenCalled());
    const saved = last(api.saveProfile.mock.calls)[0] as ReturnType<
      typeof profile
    >;
    expect(saved.rules.map((item) => item.value)).toContain(
      "builtin_cn_domains"
    );
    expect(saved.rules.every((item) => item.target.kind === "direct")).toBe(
      true
    );
    expect(saved.runtime.default_target).toEqual({
      kind: "outbound",
      id: "node_tokyo",
    });
  });
});

describe("Secondary workspaces", () => {
  it("resolves DNS through the runtime and saves DNS policy changes", async () => {
    await open("lookup");
    const hostInput = await screen.findByLabelText("域名");
    fireEvent.change(hostInput, { target: { value: "example.com" } });
    fireEvent.click(screen.getByRole("button", { name: "在线解析测试" }));
    await waitFor(() =>
      expect(api.dnsLookup).toHaveBeenCalledWith("example.com")
    );
    expect(await screen.findByText("93.184.216.34")).toBeInTheDocument();

    expect(screen.queryByRole("switch", { name: "启用 IPv6" })).toBeNull();
    fireEvent.click(screen.getByRole("link", { name: "DNS 策略" }));
    fireEvent.click(await screen.findByRole("switch", { name: "启用 IPv6" }));
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(api.saveProfile).toHaveBeenCalled());
    const saved = last(api.saveProfile.mock.calls)[0] as ReturnType<
      typeof profile
    >;
    expect(saved.dns.ipv6).toBe(false);
  });

  it("shows transparent DNS ingress stats, recent decisions and toggles Fake-IP", async () => {
    api.dnsState.mockResolvedValue(
      dnsState({
        ingress: {
          queries: 7,
          fake_answers: 5,
          direct_answers: 1,
          forwarded: 1,
          rejected: 0,
          failures: 0,
          fake_entries: 4,
          evidence_entries: 3,
        },
        recent: [
          {
            at_ms: 1,
            domain: "proxy.test",
            qtype: 1,
            app_key: "bundle:com.example.browser",
            rule_id: "proxy_rule",
            rule_label: "代理规则",
            outbound_label: "代理出口",
            outbound_kind: "socks5",
            path: "fake_ip_proxy",
            rcode: 0,
            cached: false,
            duration_ms: 12,
          },
        ],
      })
    );
    await open("lookup");
    expect(
      await screen.findByText(/接管查询 7 · Fake-IP 应答 5/)
    ).toBeInTheDocument();
    expect(await screen.findByText("proxy.test")).toBeInTheDocument();
    expect(
      await screen.findByText("Fake-IP · 代理节点远端解析")
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("switch", { name: "Fake-IP 域名映射" })
    ).toBeNull();
    fireEvent.click(screen.getByRole("link", { name: "DNS 策略" }));
    fireEvent.click(
      await screen.findByRole("switch", { name: "Fake-IP 域名映射" })
    );
    fireEvent.click(screen.getByRole("button", { name: "保存" }));
    await waitFor(() => expect(api.saveProfile).toHaveBeenCalled());
    const saved = last(api.saveProfile.mock.calls)[0] as ReturnType<
      typeof profile
    >;
    expect(saved.dns.fake_ip).toBe(true);
  });

  it("generates a CA and persists exact-host capture policy", async () => {
    api.httpsDebugView.mockResolvedValue(
      httpsDebug({ ca_present: false, ca_fingerprint: null, ca_cert_pem: null })
    );
    await open("mitm");
    expect(await screen.findByText("未生成")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "生成调试 CA" }));
    await waitFor(() => expect(api.httpsDebugGenerateCa).toHaveBeenCalled());

    const hosts = screen.getByLabelText("授权域名（精确匹配，每行一个）");
    fireEvent.change(hosts, {
      target: { value: "api.example.com\napi2.example.com" },
    });
    fireEvent.click(screen.getByRole("switch", { name: "启用 HTTPS 调试" }));
    fireEvent.click(screen.getByRole("button", { name: "保存抓包设置" }));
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

  it("previews modules and does not claim an enabled module is effective while proxy/MITM are off", async () => {
    api.moduleView.mockResolvedValue(
      moduleView({
        modules: [
          {
            ...moduleView().modules[0],
            enabled: true,
            active: true,
          },
        ],
        active: 1,
      })
    );
    await open("modules");
    expect(await screen.findByText("Demo")).toBeInTheDocument();
    expect(
      screen.getByText(/已启用 · 需连接代理并开启 HTTPS 调试后生效/)
    ).toBeInTheDocument();
    const toggle = screen.getByRole("switch", { name: "启用 Demo" });
    fireEvent.click(toggle);
    await waitFor(() =>
      expect(api.moduleSetEnabled).toHaveBeenCalledWith("m-demo", false)
    );

    const editor = screen.getByRole("textbox", { name: "导入模块 .sgmodule" });
    fireEvent.change(editor, {
      target: {
        value: "#!name=Demo\n[Rule]\nDOMAIN-SUFFIX,example.com,DIRECT",
      },
    });
    fireEvent.click(screen.getByRole("button", { name: "预览" }));
    await waitFor(() => expect(api.modulePreview).toHaveBeenCalled());
    expect(await screen.findByText("demo module")).toBeInTheDocument();
    fireEvent.click(
      screen.getByRole("button", { name: "确认导入（默认停用）" })
    );
    await waitFor(() => expect(api.moduleImport).toHaveBeenCalled());
  });

  it("keeps routing help and each unmatched request's evidence behind separate disclosures", async () => {
    const sample = aiView().correlations[0];
    api.aiView.mockResolvedValue(
      aiView({
        enabled: false,
        ai_ingress_active: false,
        correlations: ["req_a", "req_b"].map((request_id) => ({
          ...sample,
          request_id,
          gateway_controlled: false,
          connections: [],
          evidence: "未启用路由，使用系统网络",
          note: "需要固定出口时可开启路由",
        })),
      })
    );
    await open("ai");
    expect(await screen.findByText("AI 网络路由未启用")).toBeVisible();
    expect(screen.getAllByText("未接管")).toHaveLength(2);
    const help = screen.getByText(/仅基于目标域名与时间窗关联/);
    expect(help).not.toBeVisible();
    expect(screen.getByText(/127.0.0.1:41000/)).not.toBeVisible();
    const notes = screen.getAllByText("需要固定出口时可开启路由");
    for (const note of notes) expect(note).not.toBeVisible();
    fireEvent.click(screen.getAllByText("Example AI")[0]);
    expect(notes[0]).toBeVisible();
    expect(notes[1]).not.toBeVisible();
    expect(screen.getByText("req_a")).toBeVisible();
    expect(screen.getAllByText(/使用系统网络/)[0]).toBeVisible();
    expect(screen.getAllByText("没有匹配的连接记录")[0]).toBeVisible();
    fireEvent.click(screen.getByText("关联说明"));
    expect(help).toBeVisible();
  });

  it("shows correlated AI paths with evidence", async () => {
    await open("ai");
    expect(await screen.findByText("req_1")).toBeInTheDocument();
    expect(screen.getByText("Example AI")).toBeInTheDocument();
    expect(screen.getByText("经网关接管")).toBeInTheDocument();
    expect(screen.getByText(/#9 api\.example\.com:443/)).toBeInTheDocument();
    expect(screen.getByText(/仅基于目标域名与时间窗关联/)).toBeInTheDocument();
    expect(screen.getByText("Tokyo")).toBeVisible();
    fireEvent.click(screen.getByText("Example AI"));
    fireEvent.click(screen.getByRole("link", { name: /#9 api/ }));
    expect(
      await screen.findByRole("complementary", { name: "连接详情" })
    ).toHaveTextContent("DOMAIN-SUFFIX example.com");
    expect(screen.queryByText("93.184.216.34:443")).toBeNull();
  });

  it("manages profiles, warns on terminal env while disconnected, and exports without secrets", async () => {
    api.overview.mockResolvedValue(
      overview({ gateway: gateway({ state: "disabled", listen: null }) })
    );
    await open("settings");
    expect((await screen.findAllByText("Default")).length).toBeGreaterThan(0);
    fireEvent.click(screen.getByRole("link", { name: "终端代理" }));
    expect(
      await screen.findByText("启动代理服务后即可复制终端命令。")
    ).toBeInTheDocument();

    fireEvent.click(screen.getByRole("link", { name: "启动与端口" }));
    fireEvent.click(
      await screen.findByRole("switch", { name: "启动网络中心时自动连接" })
    );
    expect(screen.queryByLabelText("默认出口")).toBeNull();
    expect(screen.queryByLabelText("分流模式")).toBeNull();
    expect(
      screen
        .getAllByRole("link", { name: /接管方式/ })
        .some((link) => link.getAttribute("href") === "/network/takeover")
    ).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "保存基本设置" }));
    await waitFor(() => expect(api.saveProfile).toHaveBeenCalled());
    const saved = last(api.saveProfile.mock.calls)[0] as ReturnType<
      typeof profile
    >;
    expect(saved.inbound.auto_connect).toBe(true);
    // Saving basic settings preserves the unified takeover selection.
    expect(saved.inbound.system_proxy).toBe(false);
    await waitFor(() =>
      expect(
        screen.getByRole("button", { name: "保存基本设置" })
      ).toBeDisabled()
    );
    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "取消" })).toBeNull()
    );

    fireEvent.click(screen.getByRole("link", { name: "配置管理" }));
    fireEvent.click(
      await screen.findByRole("button", { name: "导出原生配置" })
    );
    const exportDialog = await screen.findByRole("dialog", {
      name: "导出原生配置",
    });
    expect(within(exportDialog).getByText("不含凭据")).toBeInTheDocument();
    const closeButtons = within(exportDialog).getAllByRole("button", {
      name: "关闭",
    });
    fireEvent.click(closeButtons[closeButtons.length - 1]);

    fireEvent.click(screen.getByRole("button", { name: "新建配置" }));
    const createDialog = screen.getByRole("dialog", { name: "新建配置" });
    fireEvent.change(within(createDialog).getByLabelText("配置名称"), {
      target: { value: "Work" },
    });
    fireEvent.click(within(createDialog).getByRole("button", { name: "保存" }));
    await waitFor(() => expect(api.createProfile).toHaveBeenCalledWith("Work"));
  });

  it("collapses large importer warning lists so settings stay reachable", async () => {
    const issues = Array.from({ length: 360 }, (_, index) => ({
      severity: "warning" as const,
      code: `warn_${index}`,
      field: `proxies[${index}]`,
      message: `节点 node-${index} 警告`,
      related_id: "sub_1",
    }));
    const prof = profile({ import_issues: issues });
    const cfg = config(prof);
    api.getActiveProfile.mockResolvedValue(prof);
    api.getConfig.mockResolvedValue(cfg);
    api.proxyCenter.mockResolvedValue(proxyCenter(prof));
    await open("settings");

    expect(await screen.findByText("节点 node-0 警告")).toBeInTheDocument();
    expect(screen.getAllByText(/^节点 node-\d+ 警告$/)).toHaveLength(4);
    expect(screen.queryByText("节点 node-359 警告")).toBeNull();
    const toggle = screen.getByRole("button", { name: "展开全部 360 条提示" });
    fireEvent.click(toggle);
    const lastWarning = await screen.findByText("节点 node-359 警告");
    expect(screen.getAllByText(/^节点 node-\d+ 警告$/)).toHaveLength(360);
    expect(lastWarning).toBeInTheDocument();
    const list = screen.getByRole("group", { name: "提示与差异" });
    expect(list).toContainElement(lastWarning);
    expect(list).toHaveClass("max-h-60", "overflow-y-auto");
    expect(list).toHaveAttribute("tabindex", "0");
    expect(list).not.toContainElement(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    fireEvent.click(screen.getByRole("button", { name: "收起提示" }));
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(screen.getAllByText(/^节点 node-\d+ 警告$/)).toHaveLength(4);
    expect(screen.queryByText("节点 node-359 警告")).toBeNull();
  });
});

describe("M1-R9 transparent app proxy UI", () => {
  const liveTransparent = (
    over: Parameters<typeof transparentCenter>[0] = {}
  ) =>
    transparentCenter({
      service: {
        platform_supported: true,
        enabled: true,
        bridge_running: true,
        gateway_ready: true,
        socket_path: "/tmp/bridge.sock",
        protocol_version: 1,
        peer_requirement_configured: true,
        connected_clients: 1,
        detail: "active",
        bridge: null,
      },
      host: {
        ok: true,
        embedded: true,
        host_entitlement: true,
        system_extension_install_entitlement: true,
        activation_state: "activated",
        configured: true,
        enabled: true,
        connection_state: "connected",
      },
      ...over,
    });

  it("keeps uninstall out of the takeover page and stops transparent takeover through the unified action", async () => {
    const live = liveTransparent();
    api.transparentStatus.mockResolvedValue(live);
    api.takeoverView.mockResolvedValue(
      takeoverView({
        active_mode: "transparent",
        configured_mode: "transparent",
        modes: {
          transparent: {
            state: "active",
            available: true,
            identity_state: "match",
          },
        },
        recovery: { state: "ready", can_retry: false },
      })
    );
    api.applyTakeoverMode.mockResolvedValue(
      takeoverView({
        active_mode: "local_proxy",
        configured_mode: "local_proxy",
        modes: { transparent: { state: "ready", available: true } },
      })
    );
    await open("takeover");
    await screen.findByRole("radio", { name: "智能应用代理" });
    expect(screen.getByRole("radio", { name: "智能应用代理" })).toBeChecked();
    expect(screen.getAllByText("已接管").length).toBeGreaterThan(0);

    const statusRow = await screen.findByTestId("transparent-extension-status");
    expect(statusRow).toHaveTextContent("已安装 · 已获得系统批准");
    expect(statusRow).toHaveTextContent("正常");
    expect(
      screen.queryByRole("button", { name: /卸载|清理扩展|停用并清理/ })
    ).not.toBeInTheDocument();
    expect(screen.getByRole("link", { name: "高级管理" })).toHaveAttribute(
      "href",
      "/network/extensions"
    );

    fireEvent.click(screen.getByRole("button", { name: "停止接管" }));
    await waitFor(() =>
      expect(api.applyTakeoverMode).toHaveBeenCalledWith("local_proxy", false)
    );
    expect(
      await screen.findByText(/已停止自动接管，代理服务保持运行/)
    ).toBeVisible();
    expect(api.transparentUninstall).not.toHaveBeenCalled();
    expect(api.setTransparentEnabled).not.toHaveBeenCalled();
  });

  it("moves uninstall to advanced settings behind an explicit confirmation dialog", async () => {
    api.transparentStatus.mockResolvedValue(liveTransparent());
    await open("extensions");
    const uninstall = await screen.findByRole("button", {
      name: "卸载系统扩展…",
    });
    fireEvent.click(uninstall);
    const dialog = await screen.findByRole("dialog", {
      name: "卸载 MuxLayer 系统扩展？",
    });
    expect(
      within(dialog).getByText(/这不是关闭透明应用代理/)
    ).toBeInTheDocument();
    const confirm = within(dialog).getByRole("button", {
      name: "确认卸载",
    });
    expect(confirm).toBeDisabled();

    fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));
    expect(
      screen.queryByRole("dialog", { name: "卸载 MuxLayer 系统扩展？" })
    ).not.toBeInTheDocument();
    expect(api.transparentUninstall).not.toHaveBeenCalled();

    fireEvent.click(uninstall);
    const reopened = await screen.findByRole("dialog", {
      name: "卸载 MuxLayer 系统扩展？",
    });
    fireEvent.click(
      within(reopened).getByRole("checkbox", { name: "我确认要卸载系统扩展" })
    );
    expect(
      within(reopened).getByRole("button", { name: "确认卸载" })
    ).not.toBeDisabled();
    fireEvent.click(within(reopened).getByRole("button", { name: "确认卸载" }));
    await waitFor(() =>
      expect(api.transparentUninstall).toHaveBeenCalledWith(true)
    );
  });

  it("enables smart app proxy through the unified takeover action", async () => {
    api.transparentStatus.mockResolvedValue(
      transparentCenter({
        host: {
          ...transparentCenter().host,
          embedded: true,
          host_entitlement: true,
          system_extension_install_entitlement: true,
        },
        service: {
          platform_supported: true,
          enabled: false,
          bridge_running: false,
          gateway_ready: true,
          socket_path: null,
          protocol_version: 1,
          peer_requirement_configured: true,
          connected_clients: 0,
          detail: null,
          bridge: null,
        },
      })
    );
    const active = takeoverView({
      active_mode: "transparent",
      configured_mode: "transparent",
      modes: { transparent: { state: "active", available: true } },
      recovery: { state: "ready", can_retry: false },
    });
    api.takeoverView.mockResolvedValue(takeoverView());
    api.applyTakeoverMode.mockResolvedValue(active);
    await open("takeover");
    expect(
      await screen.findByRole("radio", { name: "智能应用代理" })
    ).not.toBeChecked();
    fireEvent.click(screen.getByRole("radio", { name: "智能应用代理" }));
    expect(api.applyTakeoverMode).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "启用接管" }));
    await waitFor(() =>
      expect(api.applyTakeoverMode).toHaveBeenCalledWith("transparent", false)
    );
    expect(await screen.findByText(/已启用智能应用代理接管/)).toBeVisible();
    expect(api.setTransparentEnabled).not.toHaveBeenCalled();
  });

  it.each(["zh", "en"])(
    "guides extension approval with real actions instead of pretending it is controlled (%s)",
    async (locale) => {
      api.takeoverView.mockResolvedValue(
        takeoverView({
          configured_mode: "transparent",
          modes: {
            transparent: {
              state: "needs_approval",
              available: false,
              requires_approval: true,
            },
          },
        })
      );
      localStorage.setItem("agentgate_locale", locale);
      renderWithProviders(
        <Routes>
          <Route path="/network/:section" element={<NetworkCenter />} />
        </Routes>,
        { route: "/network/takeover" }
      );
      const zh = locale === "zh";
      expect(
        await screen.findByText(
          zh
            ? /请在“系统设置 → 登录项与扩展 → 网络扩展”中批准 MuxLayer/
            : /Approve MuxLayer in System Settings/
        )
      ).toBeInTheDocument();
      expect(
        screen.queryByRole("button", {
          name: zh ? "启用接管" : "Enable takeover",
        })
      ).toBeNull();
      fireEvent.click(
        screen.getByRole("button", {
          name: zh ? "打开系统设置" : "Open System Settings",
        })
      );
      await waitFor(() => expect(api.openExtensionSettings).toHaveBeenCalled());
    }
  );

  it("reports a starting transparent takeover honestly without claiming it is active", async () => {
    api.takeoverView.mockResolvedValue(
      takeoverView({
        active_mode: "local_proxy",
        configured_mode: "transparent",
        transitional: true,
        starting_mode: "transparent",
        modes: {
          transparent: {
            state: "starting",
            available: false,
          },
        },
      })
    );
    await open("takeover");
    expect(
      await screen.findByRole("radio", { name: "智能应用代理" })
    ).toBeChecked();
    expect(screen.getAllByText("正在启动").length).toBeGreaterThan(0);
    expect(screen.queryByText("已接管")).toBeNull();
    expect(screen.queryByRole("button", { name: "启用接管" })).toBeNull();
  });

  it("shows update guidance for an outdated embedded extension", async () => {
    api.takeoverView.mockResolvedValue(
      takeoverView({
        configured_mode: "transparent",
        modes: {
          transparent: {
            state: "outdated",
            available: true,
            installed_version: "2.0.21",
            embedded_version: "2.0.22",
            identity_state: "version_mismatch",
          },
        },
      })
    );
    await open("takeover");
    expect(
      await screen.findByText(/已安装 2\.0\.21，当前应用 2\.0\.22/)
    ).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "更新系统扩展" })
    ).toBeInTheDocument();
  });

  it.each([
    { gateway_ready: false, connected_clients: 1 },
    { gateway_ready: true, connected_clients: 0 },
  ])(
    "does not claim transparent app routing for a stale extension %j",
    async (service) => {
      const stale = liveTransparent();
      Object.assign(stale.service, service);
      api.transparentStatus.mockResolvedValue(stale);
      await open("apps");
      expect(
        await screen.findByText(/仅接入专用代理入口|透明应用代理已启用/)
      ).toHaveTextContent("仅接入专用代理入口的应用受策略控制");
    }
  );

  it("filters connections by Transparent Proxy source and labels the ingress", async () => {
    const view = connectionsView();
    const base = view.gateway.connections[0];
    view.gateway.connections = [
      {
        ...base,
        id: 101,
        protocol: "transparent_tcp",
        ingress: "transparent",
        target_host: "api.openai.com",
        target_port: 443,
        app_name: "ChatGPT",
        app_policy_id: "app_1",
        app_policy_label: "ChatGPT",
        app_key: "bundle:com.openai.chat",
      },
      {
        ...base,
        id: 102,
        protocol: "http_connect",
        ingress: "mixed",
        target_host: "legacy.example.com",
        target_port: 443,
        app_name: "curl",
        app_policy_id: null,
        app_policy_label: null,
        app_key: null,
      },
    ];
    api.connectionsView.mockResolvedValue(view);
    await open("connections");
    expect(await screen.findByText("api.openai.com:443")).toBeInTheDocument();
    expect(screen.getByText("legacy.example.com:443")).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("来源筛选"), {
      target: { value: "transparent" },
    });
    expect(screen.getByText("api.openai.com:443")).toBeInTheDocument();
    expect(
      screen.queryByText("legacy.example.com:443")
    ).not.toBeInTheDocument();
    expect(screen.getAllByText("Transparent Proxy").length).toBeGreaterThan(0);
  });

  it("labels the shared mixed listener without claiming it is the system proxy", async () => {
    const view = connectionsView();
    const base = view.gateway.connections[0];
    view.gateway.connections = [
      {
        ...base,
        id: 103,
        protocol: "http_connect",
        ingress: "mixed",
        target_host: "mixed.example.com",
        target_port: 443,
      },
    ];
    api.connectionsView.mockResolvedValue(view);
    await open("connections");
    expect(
      await screen.findByText("mixed.example.com:443")
    ).toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("来源筛选"), {
      target: { value: "system_proxy" },
    });
    expect(screen.queryByText("mixed.example.com:443")).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("来源筛选"), {
      target: { value: "mixed" },
    });
    expect(screen.getByText("mixed.example.com:443")).toBeInTheDocument();
    expect(
      screen.getAllByText("混合入口（显式/系统代理）").length
    ).toBeGreaterThan(0);
  });

  it("does not label an older installed extension as ready when its identity differs", async () => {
    api.transparentStatus.mockResolvedValue(
      liveTransparent({
        host: {
          ok: true,
          embedded: true,
          host_entitlement: true,
          system_extension_install_entitlement: true,
          activation_state: "unknown",
          configured: true,
          enabled: true,
          connection_state: "disconnected",
          embedded_version: "2.0.22",
          embedded_cdhash: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
          installed_found: true,
          installed_version: "2.0.21",
          installed_cdhash: "72a317c9860d48c5703a7aba1aea049fe6f62187",
          installed_state: "activated_enabled",
          identity_match: false,
        },
      })
    );
    await open("takeover");
    expect(await screen.findByText("需更新系统扩展")).toBeInTheDocument();
    expect(screen.queryByText("已安装 · 已启用")).not.toBeInTheDocument();
    expect(
      screen.getByText(/已安装 2\.0\.21.*当前构建 2\.0\.22/)
    ).toBeInTheDocument();
  });
});

describe("M1-R9 native TUN control plane UI", () => {
  it("shows helper onboarding truthfully and installs the network service through the unified action", async () => {
    api.tunStatus.mockResolvedValue(
      tunCenter({
        service: {
          platform_supported: true,
          enabled: false,
          bridge_running: false,
          gateway_ready: true,
          socket_path: null,
          token_path: null,
          protocol_version: 1,
          connected_clients: 0,
          mode_state: "disconnected",
          mode_detail: null,
          detail: null,
          bridge: null,
        },
      })
    );
    api.takeoverView.mockResolvedValue(
      takeoverView({
        configured_mode: "tun",
        modes: {
          tun: {
            state: "not_installed",
            available: false,
            installable: true,
            helper_state: "not_installed",
            bundled_present: true,
            installed_present: false,
          },
        },
      })
    );
    api.installTunHelper.mockResolvedValue(
      tunCenter({
        host: {
          ...tunCenter().host,
          embedded: true,
          host_entitlement: true,
          helper_state: "ready",
          helper_installed_present: true,
          helper_bundled_present: true,
        },
      }).host
    );
    await open("takeover");
    expect(
      await screen.findByRole("radio", { name: "全设备接管（TUN）" })
    ).toBeChecked();
    expect(screen.getAllByText("未安装").length).toBeGreaterThan(0);
    expect(screen.queryByText("已接管")).toBeNull();
    const install = screen.getByRole("button", { name: "安装网络服务" });
    fireEvent.click(install);
    await waitFor(() => expect(api.installTunHelper).toHaveBeenCalled());
    expect(await screen.findByText("网络服务已安装并确认就绪")).toBeVisible();
    expect(api.setTunEnabled).not.toHaveBeenCalled();
  });

  it("shows a live TUN session and stops it through the unified takeover action", async () => {
    const live = tunCenter({
      service: {
        platform_supported: true,
        enabled: true,
        bridge_running: true,
        gateway_ready: true,
        socket_path: "/tmp/tun-bridge.sock",
        token_path: "/tmp/tun-bridge.token",
        protocol_version: 1,
        connected_clients: 1,
        mode_state: "connected",
        mode_detail: null,
        detail: "active",
        bridge: null,
      },
      host: {
        ok: true,
        provider: "packet_tunnel",
        embedded: true,
        host_entitlement: true,
        system_extension_install_entitlement: true,
        activation_state: "activated",
        configured: true,
        enabled: true,
        connection_state: "connected",
        helper_state: "ready",
      },
    });
    api.tunStatus.mockResolvedValue(live);
    api.takeoverView.mockResolvedValue(
      takeoverView({
        active_mode: "tun",
        configured_mode: "tun",
        modes: { tun: { state: "active", available: true } },
        recovery: { state: "ready", can_retry: false },
      })
    );
    api.applyTakeoverMode.mockResolvedValue(
      takeoverView({
        active_mode: "local_proxy",
        configured_mode: "local_proxy",
        modes: { tun: { state: "ready", available: true } },
      })
    );
    await open("takeover");
    expect(
      await screen.findByRole("radio", { name: "全设备接管（TUN）" })
    ).toBeChecked();
    expect(screen.getAllByText("已接管").length).toBeGreaterThan(0);
    expect(screen.getByText(/无法提供可靠的软件身份/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "停止接管" }));
    await waitFor(() =>
      expect(api.applyTakeoverMode).toHaveBeenCalledWith("local_proxy", false)
    );
    expect(api.setTunEnabled).not.toHaveBeenCalled();
    expect(api.setTransparentEnabled).not.toHaveBeenCalled();
  });

  it("shows a real TUN recovery-in-progress state while waiting for independent recovery", async () => {
    api.tunStatus.mockResolvedValue(
      tunCenter({
        service: {
          platform_supported: true,
          enabled: true,
          bridge_running: false,
          gateway_ready: true,
          socket_path: null,
          token_path: null,
          protocol_version: 1,
          connected_clients: 0,
          mode_state: "recovering",
          mode_detail: null,
          detail: "recovery_pending",
          bridge: null,
        },
        host: {
          ok: true,
          provider: "native_utun",
          embedded: true,
          host_entitlement: true,
          system_extension_install_entitlement: true,
          activation_state: "native_utun",
          configured: false,
          enabled: false,
          connection_state: "disconnected",
          journal_pending: true,
          last_recovery: null,
        },
      })
    );
    api.takeoverView.mockResolvedValue(
      takeoverView({
        configured_mode: "tun",
        modes: {
          tun: { state: "recovering", available: false, helper_state: "ready" },
        },
        recovery: { state: "recovering", can_retry: false },
      })
    );
    await open("takeover");
    expect(await screen.findByText(/正在等待独立恢复完成/)).toBeInTheDocument();
    expect(screen.getAllByText("正在恢复").length).toBeGreaterThan(0);
  });

  it("shows completed, failed and third-party conflict TUN recovery states truthfully", async () => {
    api.tunStatus.mockResolvedValue(
      tunCenter({
        host: {
          ok: true,
          provider: "native_utun",
          embedded: true,
          host_entitlement: true,
          system_extension_install_entitlement: true,
          activation_state: "native_utun",
          configured: false,
          enabled: false,
          connection_state: "disconnected",
          journal_pending: false,
          last_recovery: "cleanup: removed=6 absent=0",
        },
      })
    );
    const completed = renderPage(<NetworkCenter />, {
      path: "/network/:section",
      route: "/network/takeover",
    });
    expect(
      await screen.findByText(/cleanup: removed=6 absent=0/)
    ).toHaveTextContent("TUN 恢复日志已清理，尚未验证网络连通性。");
    completed.unmount();

    api.tunStatus.mockResolvedValue(
      tunCenter({
        service: {
          platform_supported: true,
          enabled: false,
          bridge_running: false,
          gateway_ready: true,
          socket_path: null,
          token_path: null,
          protocol_version: 1,
          connected_clients: 0,
          mode_state: "error",
          mode_detail: "tun_stop_incomplete: helper timeout",
          detail: null,
          bridge: null,
        },
        host: {
          ok: true,
          provider: "native_utun",
          embedded: true,
          host_entitlement: true,
          system_extension_install_entitlement: true,
          activation_state: "native_utun",
          configured: false,
          enabled: false,
          connection_state: "disconnected",
          journal_pending: true,
          last_recovery: "cleanup_conflicts=2",
        },
      })
    );
    const conflict = renderPage(<NetworkCenter />, {
      path: "/network/:section",
      route: "/network/takeover",
    });
    expect(
      await screen.findByText(/网络恢复遇到第三方冲突.*cleanup_conflicts=2/)
    ).toBeInTheDocument();
    conflict.unmount();

    api.tunStatus.mockResolvedValue(
      tunCenter({
        service: {
          platform_supported: true,
          enabled: true,
          bridge_running: false,
          gateway_ready: true,
          socket_path: null,
          token_path: null,
          protocol_version: 1,
          connected_clients: 0,
          mode_state: "error",
          mode_detail: "tun_stop_incomplete: helper timeout",
          detail: null,
          bridge: null,
        },
        host: {
          ok: true,
          provider: "native_utun",
          embedded: true,
          host_entitlement: true,
          system_extension_install_entitlement: true,
          activation_state: "native_utun",
          configured: false,
          enabled: false,
          connection_state: "disconnected",
          journal_pending: true,
          last_recovery: null,
        },
      })
    );
    await open("takeover");
    expect(
      await screen.findByText(/网络恢复失败或需要处理：tun_stop_incomplete/)
    ).toBeInTheDocument();
  });

  it("renders watchdog host-health anomaly, external outage, third-party change and verified recovery states", async () => {
    const hostBase = {
      ok: true,
      provider: "native_utun",
      embedded: true,
      host_entitlement: true,
      system_extension_install_entitlement: true,
      activation_state: "native_utun",
      configured: true,
      enabled: true,
      connection_state: "connected",
    };
    api.tunStatus.mockResolvedValue(
      tunCenter({
        host: {
          ...hostBase,
          health_state: "health_anomaly",
          health_detail: "system DNS fails while physical DNS succeeds",
          health_consecutive_failures: 2,
        },
      })
    );
    const anomaly = renderPage(<NetworkCenter />, {
      path: "/network/:section",
      route: "/network/takeover",
    });
    expect(
      await screen.findByText(/检测到主机 DNS\/网络异常.*2 次/)
    ).toBeInTheDocument();
    anomaly.unmount();

    api.tunStatus.mockResolvedValue(
      tunCenter({
        host: {
          ...hostBase,
          health_state: "external_outage",
          health_detail: "system and physical DNS both fail",
          health_consecutive_failures: 0,
        },
      })
    );
    const external = renderPage(<NetworkCenter />, {
      path: "/network/:section",
      route: "/network/takeover",
    });
    expect(
      await screen.findByText(/检测到外部网络异常.*暂不归因于 MuxLayer/)
    ).toBeInTheDocument();
    external.unmount();

    api.tunStatus.mockResolvedValue(
      tunCenter({
        host: {
          ...hostBase,
          health_state: "third_party_change",
          health_detail: "default route changed",
          health_consecutive_failures: 0,
        },
      })
    );
    const third = renderPage(<NetworkCenter />, {
      path: "/network/:section",
      route: "/network/takeover",
    });
    expect(
      await screen.findByText(/检测到默认路由\/第三方网络变化/)
    ).toBeInTheDocument();
    third.unmount();

    api.tunStatus.mockResolvedValue(
      tunCenter({
        host: {
          ...hostBase,
          health_state: "recovering",
          health_detail:
            "network health anomaly confirmed after 3 consecutive probes",
          health_consecutive_failures: 3,
        },
      })
    );
    const recovering = renderPage(<NetworkCenter />, {
      path: "/network/:section",
      route: "/network/takeover",
    });
    expect(await screen.findByText(/正在等待独立恢复完成/)).toBeInTheDocument();
    recovering.unmount();

    api.tunStatus.mockResolvedValue(
      tunCenter({
        host: {
          ...hostBase,
          enabled: false,
          connection_state: "disconnected",
          journal_pending: true,
          health_state: "recovery_failed",
          health_detail: "watchdog cleanup failed",
          last_recovery: "recovered: removed=0 absent=0",
        },
      })
    );
    const failed = renderPage(<NetworkCenter />, {
      path: "/network/:section",
      route: "/network/takeover",
    });
    expect(
      await screen.findByText(/网络恢复失败或需要处理：watchdog cleanup failed/)
    ).toBeInTheDocument();
    expect(screen.queryByText(/正在等待独立恢复完成/)).toBeNull();
    expect(screen.queryByText(/网络恢复完成|TUN 恢复日志已清理/)).toBeNull();
    failed.unmount();

    api.tunStatus.mockResolvedValue(
      tunCenter({
        host: {
          ...hostBase,
          enabled: false,
          connection_state: "disconnected",
          health_state: "recovered",
          health_detail: "journal recovery completed: removed=6 absent=0",
          health_consecutive_failures: 3,
        },
      })
    );
    await open("takeover");
    expect(
      await screen.findByText(/journal recovery completed: removed=6 absent=0/)
    ).toHaveTextContent("TUN 恢复日志已清理，尚未验证网络连通性。");
  });

  it.each(["zh", "en"])(
    "distinguishes a cleared watchdog journal from verified connectivity (%s)",
    async (locale) => {
      const status = tunCenter();
      status.host.health_state = "recovered";
      status.host.health_detail = "journal cleared after hard-kill escalation";
      api.tunStatus.mockResolvedValue(status);
      localStorage.setItem("agentgate_locale", locale);
      renderWithProviders(
        <Routes>
          <Route path="/network/:section" element={<NetworkCenter />} />
        </Routes>,
        { route: "/network/takeover" }
      );

      const notice = await screen.findByText(
        /journal cleared after hard-kill escalation/
      );
      expect(notice).not.toHaveTextContent(
        /网络恢复完成|Network recovery completed/i
      );
      expect(notice).toHaveTextContent(
        locale === "zh"
          ? /TUN 恢复日志已清理.*尚未验证网络连通性/
          : /TUN recovery journal cleared.*connectivity has not been verified/i
      );
    }
  );

  it("shows verified coexistence evidence, preserved networks and DNS", async () => {
    await open("takeover");
    expect(await screen.findByTestId("coexistence-summary")).toHaveTextContent(
      /0\.0\.0\.0\/1, 128\.0\.0\.0\/1/
    );
    expect(screen.getByText("无冲突，可共存")).toBeInTheDocument();
    expect(screen.getByText("Tailscale Mesh")).toBeInTheDocument();
    expect(
      screen.getAllByText(/100\.100\.100\.100\/32/).length
    ).toBeGreaterThan(0);
    expect(screen.getByText("局域网 / 物理直连")).toBeInTheDocument();
    expect(screen.getByText(/仅进程提示/)).toBeInTheDocument();
    expect(screen.getAllByText(/lan → 223\.5\.5\.5/).length).toBeGreaterThan(0);
    expect(screen.getAllByText(/utun7/).length).toBeGreaterThan(0);
    expect(
      screen.getByText(/高级详情（utun \/ 路由 \/ DNS \/ Journal）/)
    ).toBeInTheDocument();
  });

  it("shows a helper-confirmed pending journal without direct file access", async () => {
    api.tunCoexistence.mockResolvedValue(
      coexistenceView({
        own: { journal_present: false, journal_pending: true, routes: [] },
      })
    );
    await open("takeover");
    expect(
      await screen.findByText(/Journal：.*待恢复 true/)
    ).toBeInTheDocument();
    expect(screen.queryByText("日志状态未知")).toBeNull();
  });

  describe.each(["zh", "en"])("TUN conflict guidance (%s)", (locale) => {
    it("distinguishes an unreadable journal from pending recovery", async () => {
      api.tunCoexistence.mockResolvedValue(
        coexistenceView({
          classification: "unconfirmed",
          own: {
            journal_present: false,
            journal_pending: false,
            journal_stage: "unreadable",
            routes: [],
          },
          findings: [
            {
              scenario: "own_journal_unreadable",
              classification: "unconfirmed",
              blocking: true,
              summary: "",
              evidence: [],
            },
          ],
        })
      );
      localStorage.setItem("agentgate_locale", locale);
      renderWithProviders(
        <Routes>
          <Route path="/network/:section" element={<NetworkCenter />} />
        </Routes>,
        { route: "/network/takeover" }
      );
      const notice = await screen.findByTestId("coexistence-conflicts");
      expect(notice).toHaveTextContent(
        locale === "zh"
          ? /无法确认.*日志.*特权服务/
          : /cannot verify.*journal.*helper/i
      );
      expect(
        screen.getByText(
          locale === "zh" ? "日志状态未知" : "Journal status unknown"
        )
      ).toBeInTheDocument();
      expect(
        screen.queryByText(
          /无活动会话或可读|No active session or readable|未完成的路由事务|unfinished MuxLayer route/i
        )
      ).toBeNull();
      expect(api.setTunEnabled).not.toHaveBeenCalled();
    });

    it.each<[string, string[]]>([
      ["third_party_global_tun", ["0.0.0.0/0"]],
      ["split_default_takeover", ["0.0.0.0/1"]],
      [
        "split_default_takeover",
        ["0.0.0.0/2", "64.0.0.0/2", "128.0.0.0/2", "192.0.0.0/2"],
      ],
    ])(
      "keeps the local proxy option clear for %s %j",
      async (scenario, prefixes) => {
        api.tunCoexistence.mockResolvedValue(
          coexistenceView({
            classification: "explicit",
            findings: [
              {
                scenario,
                classification: "explicit",
                blocking: true,
                summary: "conflict",
                evidence: prefixes.map((prefix) => ({
                  interface: "utun9",
                  family: "v4",
                  destination_prefix: prefix,
                  scope: "global",
                  owner: "third_party",
                  ownership_confidence: "confirmed",
                  conflict_type: scenario,
                  user_action: "",
                })),
              },
            ],
          })
        );
        localStorage.setItem("agentgate_locale", locale);
        renderWithProviders(
          <Routes>
            <Route path="/network/:section" element={<NetworkCenter />} />
          </Routes>,
          { route: "/network/takeover" }
        );

        const notice = await screen.findByTestId("coexistence-conflicts");
        for (const prefix of prefixes) expect(notice).toHaveTextContent(prefix);
        if (prefixes.length > 1) {
          expect(notice).not.toHaveTextContent("/1");
          expect(notice).toHaveTextContent(
            locale === "zh"
              ? "第三方分流默认路由"
              : /third-party split default routes/i
          );
        }
        expect(notice).toHaveTextContent(
          locale === "zh" ? "MuxLayer 原生 TUN" : /MuxLayer.s native TUN/i
        );
        expect(notice).toHaveTextContent(
          locale === "zh"
            ? /保留第三方 TUN.*手动.*本地代理端口/
            : /keep the other TUN.*manually.*local proxy port/i
        );
        expect(notice).toHaveTextContent(
          locale === "zh"
            ? /启用 MuxLayer 全局 TUN 前.*解除.*冲突/
            : /resolve.*conflict before enabling global TUN in MuxLayer/i
        );
        expect(notice).not.toHaveTextContent(
          /全部互联网流量|all internet traffic/i
        );
        expect(api.setTunEnabled).not.toHaveBeenCalled();
        expect(api.setSystemProxy).not.toHaveBeenCalled();
        expect(api.setTransparentEnabled).not.toHaveBeenCalled();
      }
    );
  });

  it("renders conflict evidence and saves the coexistence strategy", async () => {
    api.tunCoexistence.mockResolvedValue(
      coexistenceView({
        classification: "explicit",
        detail: "third_party_global_default:utun6",
        preserved_routes: [],
        preserved_dns: [],
        findings: [
          {
            scenario: "tailscale_exit_node",
            classification: "explicit",
            detail: "third_party_global_default:utun6",
            blocking: true,
            summary: "conflict",
            evidence: [
              {
                interface: "utun6",
                family: "v4",
                destination_prefix: "0.0.0.0/0",
                scope: "global",
                existing_next_hop: "100.100.100.100",
                planned_next_hop: "MuxLayer",
                owner: "third_party",
                ownership_confidence: "inferred",
                provider_hint: "tailscale",
                conflict_type: "tailscale_exit_node_global_default",
                coexist_condition: null,
                user_action: "",
              },
            ],
          },
        ],
      })
    );
    await open("takeover");
    expect(
      await screen.findByTestId("coexistence-conflicts")
    ).toBeInTheDocument();
    expect(screen.getAllByText("原生 TUN 接管冲突").length).toBeGreaterThan(0);
    expect(screen.getByText(/Exit Node/)).toHaveTextContent(
      /保留.*手动.*本地代理端口/
    );
    expect(
      screen.getByText(
        /utun6 · IPv4 · 0\.0\.0\.0\/0 · 全局 · 现有下一跳: 100\.100\.100\.100/
      )
    ).toBeInTheDocument();
    fireEvent.change(screen.getByRole("combobox", { name: "共存策略" }), {
      target: { value: "exclusive" },
    });
    await waitFor(() =>
      expect(api.saveProfile).toHaveBeenCalledWith(
        expect.objectContaining({
          coexistence: expect.objectContaining({ strategy: "exclusive" }),
        })
      )
    );
  });

  it("labels the development TUN simulator honestly instead of claiming system takeover", async () => {
    api.tunStatus.mockResolvedValue(
      tunCenter({
        service: {
          platform_supported: true,
          enabled: true,
          bridge_running: true,
          gateway_ready: true,
          socket_path: "/tmp/tun-bridge.sock",
          token_path: "/tmp/tun-bridge.token",
          protocol_version: 1,
          connected_clients: 1,
          mode_state: "connected",
          mode_detail: null,
          detail: "active",
          bridge: null,
        },
        host: {
          ok: true,
          provider: "packet_tunnel",
          simulated: true,
          embedded: true,
          host_entitlement: true,
          system_extension_install_entitlement: true,
          activation_state: "dev_simulated",
          configured: true,
          enabled: true,
          connection_state: "connected",
        },
      })
    );
    api.takeoverView.mockResolvedValue(
      takeoverView({
        configured_mode: "tun",
        modes: {
          tun: {
            state: "simulated",
            available: true,
            helper_state: "ready",
            simulated: true,
          },
        },
      })
    );
    await open("takeover");
    expect(await screen.findByText("模拟运行")).toBeVisible();
    expect(screen.queryByText("已接管")).toBeNull();
    expect(
      await screen.findByText(/本地 TUN 会话模拟器认证/)
    ).toBeInTheDocument();
    expect(
      screen.getByText(/不会接管系统路由、DNS 或真实流量/)
    ).toBeInTheDocument();
  });

  it("keeps conflicts visible even for a simulated TUN host", async () => {
    const tun = tunCenter();
    tun.host.simulated = true;
    tun.service.mode_state = "conflict";
    api.tunStatus.mockResolvedValue(tun);
    api.takeoverView.mockResolvedValue(
      takeoverView({
        configured_mode: "tun",
        modes: {
          tun: {
            state: "simulated",
            available: true,
            helper_state: "ready",
            simulated: true,
          },
        },
      })
    );
    await open("takeover");
    expect(await screen.findByText("模拟运行")).toBeVisible();
    expect(screen.getByText(/检测到 TUN 与其他网络接管/)).toBeVisible();
  });

  it("surfaces a mode conflict without calling transparent proxy or uninstall", async () => {
    api.tunStatus.mockResolvedValue(
      tunCenter({
        service: {
          platform_supported: true,
          enabled: false,
          bridge_running: false,
          gateway_ready: true,
          socket_path: null,
          token_path: null,
          protocol_version: 1,
          connected_clients: 0,
          mode_state: "conflict",
          mode_detail:
            "mode tun conflicts with external state: third_party_vpn",
          detail: "mode tun conflicts with external state: third_party_vpn",
          bridge: null,
        },
        host: {
          ok: true,
          provider: "packet_tunnel",
          embedded: true,
          host_entitlement: true,
          system_extension_install_entitlement: true,
          activation_state: "activated",
          configured: true,
          enabled: false,
          connection_state: "disconnected",
        },
      })
    );
    api.takeoverView.mockResolvedValue(
      takeoverView({
        configured_mode: "tun",
        modes: {
          tun: {
            state: "conflict",
            available: false,
            detail: "third_party_vpn",
            helper_state: "ready",
          },
        },
        recovery: { state: "conflict", can_retry: false },
      })
    );
    await open("takeover");
    expect((await screen.findAllByText("存在冲突")).length).toBeGreaterThan(0);
    expect(
      await screen.findByText(/检测到 TUN 与其他网络接管\/第三方 VPN 冲突/)
    ).toBeInTheDocument();
    const guidance = screen.getByText(/第三方 VPN\/utun 占用了默认路由/);
    expect(guidance).toHaveTextContent(/分流默认路由或 MuxLayer 隧道地址/);
    expect(guidance).toHaveTextContent("MuxLayer 不会自动停止其他服务");
    expect(guidance).toHaveTextContent(/保留第三方 TUN.*手动.*本地代理端口/);
  });
});

describe("Network interaction safeguards", () => {
  it("withdraws terminal commands when the local proxy stops outside the page", async () => {
    vi.useFakeTimers();
    try {
      const { unmount } = open("terminal");
      await act(async () => vi.advanceTimersByTimeAsync(0));
      expect(
        screen.getByRole("button", { name: "复制环境变量" })
      ).toBeEnabled();
      api.overview.mockResolvedValue(
        overview({ gateway: gateway({ state: "disabled", listen: null }) })
      );
      await act(async () => vi.advanceTimersByTimeAsync(2100));
      expect(screen.getByText("代理服务已停止")).toBeVisible();
      expect(screen.queryByRole("button", { name: "复制环境变量" })).toBeNull();
      unmount();
    } finally {
      vi.useRealTimers();
    }
  });

  it("shows the known AI routing constraint without internal milestone text", async () => {
    api.aiView.mockResolvedValue(
      aiView({
        limitations: [
          "M1 按供应商上游域名与全局分流规则选择 AI 出口；Agent 级独立出口在后续阶段提供",
        ],
      })
    );
    open("ai");
    fireEvent.click(await screen.findByText("关联说明"));
    expect(screen.getByText(/供应商上游域名/)).not.toHaveTextContent(
      /M1|后续阶段/
    );
  });

  it("does not send mode overrides or fixed app policies to global rules", async () => {
    const view = connectionsView();
    view.gateway.connections[0].rule_id = "app:app_1:policy";
    const other = {
      ...view.gateway.connections[0],
      id: 11,
      rule_id: "__mode__",
    };
    view.gateway.connections.push(other);
    api.connectionsView.mockResolvedValue(view);
    const { unmount } = open("connections?connection=9");
    const app = await screen.findByRole("complementary");
    expect(within(app).getByRole("link", { name: /应用策略/ })).toHaveAttribute(
      "href",
      "/network/apps?app=bundle%3Acom.example.browser"
    );
    expect(within(app).queryByRole("link", { name: /^规则 →/ })).toBeNull();
    unmount();
    open("connections?connection=11");
    const mode = await screen.findByRole("complementary");
    expect(
      within(mode).getByRole("link", { name: /分流模式/ })
    ).toHaveAttribute("href", "/network/proxy");
  });

  it("does not offer system takeover when not supported even with a local listener", async () => {
    api.proxyCenter.mockResolvedValue(
      proxyCenter(profile(), {
        system_proxy: systemProxy({ supported: false }),
      })
    );
    api.takeoverView.mockResolvedValue(
      takeoverView({
        configured_mode: "system_proxy",
        modes: {
          system_proxy: {
            supported: false,
            state: "unsupported",
            available: false,
            raw_state: "unsupported",
          },
        },
      })
    );
    await open("takeover");
    expect(
      await screen.findByRole("radio", { name: "系统代理" })
    ).toBeChecked();
    expect(screen.getAllByText("当前平台不支持").length).toBeGreaterThan(0);
    expect(screen.queryByRole("button", { name: "启用接管" })).toBeNull();
    expect(api.applyTakeoverMode).not.toHaveBeenCalled();
  });

  it("offers unified enable from a stopped service and keeps conflict recovery accessible", async () => {
    const stopped = gateway({ state: "disabled", listen: null });
    api.overview.mockResolvedValue(overview({ gateway: stopped }));
    api.proxyCenter.mockResolvedValue(
      proxyCenter(profile(), {
        gateway: stopped,
        system_proxy: systemProxy({
          state: "occupied",
          detail: "被其他应用占用",
        }),
      })
    );
    api.takeoverView.mockResolvedValue(
      takeoverView({
        configured_mode: "system_proxy",
        active_mode: "none",
        proxy_service: { running: false, state: "disabled", listen: null },
        modes: {
          system_proxy: {
            state: "conflict",
            available: false,
            raw_state: "occupied",
            detail: "被其他应用占用",
          },
        },
        recovery: {
          state: "conflict",
          can_retry: false,
          detail: "第三方应用占用了系统代理",
        },
      })
    );
    await open("takeover");
    expect(await screen.findByText("被其他应用占用")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "强制接管" })
    ).toBeInTheDocument();
    expect(screen.getByText("第三方应用占用了系统代理")).toBeInTheDocument();
    expect(
      screen.getByRole("button", { name: "检查恢复状态" })
    ).toBeInTheDocument();
    expect(screen.getByText(/启动代理服务仅开启本地监听/)).toBeInTheDocument();
  });

  it.each([
    "embedded",
    "host_entitlement",
    "system_extension_install_entitlement",
    "platform_supported",
  ] as const)("blocks transparent enable when %s is missing", async (flag) => {
    const state = transparentCenter();
    state.service.gateway_ready = true;
    Object.assign(state.host, {
      embedded: true,
      host_entitlement: true,
      system_extension_install_entitlement: true,
    });
    Object.assign(flag === "platform_supported" ? state.service : state.host, {
      [flag]: false,
    });
    api.transparentStatus.mockResolvedValue(state);
    const modeState =
      flag === "platform_supported"
        ? "unsupported"
        : flag === "embedded"
          ? "unsupported_build"
          : "permission_missing";
    api.takeoverView.mockResolvedValue(
      takeoverView({
        configured_mode: "transparent",
        modes: {
          transparent: {
            state: modeState,
            available: false,
          },
        },
      })
    );
    await open("takeover");
    expect(
      await screen.findByRole("radio", { name: "智能应用代理" })
    ).toBeChecked();
    expect(screen.queryByRole("button", { name: "启用接管" })).toBeNull();
    expect(api.setTransparentEnabled).not.toHaveBeenCalled();
    expect(api.applyTakeoverMode).not.toHaveBeenCalled();
  });

  it("only offers terminal commands for a real listener", async () => {
    api.overview.mockResolvedValue(
      overview({ gateway: gateway({ state: "disabled", listen: null }) })
    );
    const { unmount } = open("terminal");
    await screen.findByText("终端代理命令");
    expect(screen.queryAllByText(/127\.0\.0\.1:0/)).toHaveLength(0);
    expect(screen.queryByRole("button", { name: "复制环境变量" })).toBeNull();
    unmount();
    api.overview.mockResolvedValue(overview());
    open("terminal");
    expect(
      await screen.findByText(/export HTTP_PROXY=http:\/\/127\.0\.0\.1:5353/)
    ).toBeVisible();
    expect(screen.getByRole("button", { name: "复制环境变量" })).toBeEnabled();
  });

  it("clears DNS results on input and failure", async () => {
    open("lookup");
    const input = await screen.findByLabelText("域名");
    fireEvent.change(input, { target: { value: "first.example" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await screen.findByText("93.184.216.34");
    fireEvent.change(input, { target: { value: "second.example" } });
    expect(screen.queryByText("93.184.216.34")).toBeNull();
    api.dnsLookup.mockRejectedValueOnce(new Error("lookup failed"));
    fireEvent.keyDown(input, { key: "Enter" });
    expect(await screen.findByText("lookup failed")).toBeVisible();
    expect(screen.queryByText("93.184.216.34")).toBeNull();
  });

  it("ignores a previous lookup completed after the next one", async () => {
    let finish!: (value: ReturnType<typeof dnsLookup>) => void;
    api.dnsLookup.mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      })
    );
    open("lookup");
    const input = await screen.findByLabelText("域名");
    for (const host of ["first.example", "second.example"]) {
      fireEvent.change(input, { target: { value: host } });
      fireEvent.keyDown(input, { key: "Enter" });
    }
    await screen.findByText("93.184.216.34");
    await act(async () => finish(dnsLookup({ addresses: ["192.0.2.3"] })));
    expect(screen.queryByText("192.0.2.3")).toBeNull();
    expect(screen.getByText("93.184.216.34")).toBeVisible();
  });

  it("shows a search miss instead of CA instructions or a stale request inspector", async () => {
    open("http");
    fireEvent.click(await screen.findByText("https://api.example.com/v1"));
    await screen.findByRole("complementary", { name: "请求详情" });
    fireEvent.change(screen.getByLabelText("搜索"), {
      target: { value: "not-here" },
    });
    expect(screen.queryByRole("complementary")).toBeNull();
    expect(screen.getByText("没有匹配的请求")).toBeVisible();
    expect(screen.queryByText(/信任调试 CA/)).toBeNull();
  });

  it.each(["http", "mitm"])(
    "confirms clearing the entire capture from %s",
    async (section) => {
      open(section);
      const clear = await screen.findByRole("button", { name: "清空抓包记录" });
      if (section === "http")
        fireEvent.change(screen.getByLabelText("搜索"), {
          target: { value: "not-here" },
        });
      fireEvent.click(clear);
      expect(api.httpsDebugClearCapture).not.toHaveBeenCalled();
      const dialog = screen.getByRole("dialog");
      expect(dialog).toHaveTextContent(/全部.*无法撤销/);
      fireEvent.click(within(dialog).getByRole("button", { name: "取消" }));
      expect(api.httpsDebugClearCapture).not.toHaveBeenCalled();
      fireEvent.click(clear);
      fireEvent.click(
        within(screen.getByRole("dialog")).getByRole("button", {
          name: "确认清空",
        })
      );
      await waitFor(() =>
        expect(api.httpsDebugClearCapture).toHaveBeenCalledTimes(1)
      );
    }
  );

  it.each([
    ["startup", "混合端口（0 为自动）"],
    ["dns", "缓存上限 (秒)"],
    ["rules", "匹配值"],
    ["mitm", "授权域名（精确匹配，每行一个）"],
  ])("protects the %s draft when navigating away", async (section, label) => {
    open(section);
    const field = await screen.findByLabelText(label);
    fireEvent.change(field, { target: { value: "12345" } });
    const leave = screen.getByRole("link", { name: "活动" });
    fireEvent.click(leave);
    const dialog = screen.getByRole("dialog", { name: "放弃没保存的修改？" });
    fireEvent.click(within(dialog).getByRole("button", { name: "继续编辑" }));
    expect((field as HTMLInputElement).value).toBe("12345");
    fireEvent.click(leave);
    fireEvent.click(screen.getByRole("button", { name: "放弃修改" }));
    expect(await screen.findByText("api.example.com:443")).toBeVisible();
    expect(api.saveProfile).not.toHaveBeenCalled();
  });

  it("avoids contradictory connection and source filters", async () => {
    open("connections");
    const select = await screen.findByLabelText("来源筛选");
    expect(within(select).queryByRole("option", { name: "已接管" })).toBeNull();
    expect(within(select).queryByRole("option", { name: "仅观测" })).toBeNull();
    fireEvent.change(select, { target: { value: "tun" } });
    expect(screen.getByRole("button", { name: /^仅观测/ })).toHaveTextContent(
      "仅观测 1"
    );
    fireEvent.click(screen.getByRole("button", { name: /^仅观测/ }));
    expect(screen.queryByLabelText("来源筛选")).toBeNull();
    expect(screen.getByText("93.184.216.34:443")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: /^全部/ }));
    expect(screen.getByLabelText("来源筛选")).toHaveValue("all");
  });

  it("counts the actual results for closed deep links and search", async () => {
    const view = connectionsView();
    Object.assign(view.gateway.connections[0], {
      status: "closed",
      disconnectable: false,
    });
    api.connectionsView.mockResolvedValue(view);
    open("connections?connection=9");
    await screen.findByRole("complementary");
    expect(screen.getByRole("button", { name: /^全部/ })).toHaveTextContent(
      "全部 1"
    );
    fireEvent.change(screen.getByLabelText("搜索"), {
      target: { value: "not-here" },
    });
    expect(screen.getByRole("button", { name: /^全部/ })).toHaveTextContent(
      "全部 0"
    );
    expect(screen.getByRole("button", { name: /^历史连接/ })).toHaveTextContent(
      "历史连接 0"
    );
  });

  it("locates the matched rule in the editor", async () => {
    const prof = profile();
    prof.rules.unshift({
      ...prof.rules[0],
      id: "other",
      value: "other.example",
    });
    api.getActiveProfile.mockResolvedValue(prof);
    open("connections?connection=9");
    fireEvent.click(await screen.findByRole("link", { name: /^规则 →/ }));
    const field = await screen.findByDisplayValue("example.com");
    expect(field.closest('[aria-current="true"]')).not.toBeNull();
    expect(field.closest('[aria-current="true"]')).toHaveFocus();
  });

  it("identifies a missing rule without marking the fallback as a hit", async () => {
    open("rules?focus=removed");
    expect(
      await screen.findByText(/当前全局规则中找不到.*removed/)
    ).toBeVisible();
  });

  it("shows startup warnings under a single diagnostics heading", async () => {
    api.startupWarnings.mockResolvedValue(["启动时恢复失败"]);
    open("diagnostics");
    await screen.findByText("启动时恢复失败");
    expect(screen.getAllByRole("heading", { name: "网络诊断" })).toHaveLength(
      1
    );
    expect(screen.queryByText(/startup_warning/)).toBeNull();
  });
  it("explains that system proxy cannot capture processes like NodeService", async () => {
    await open("takeover");
    const description = await screen.findByText(/不遵循系统代理/);
    expect(description).toHaveTextContent(/NodeService/);
    expect(description).toHaveTextContent(/智能应用代理/);
    expect(description).toHaveTextContent(/全设备接管/);
  });

  it.each([
    ["dns", "默认解析方式"],
    ["startup", "测速目标"],
    ["mitm", "启用 HTTPS 调试"],
  ])("avoids milestone names in %s guidance", async (section, label) => {
    open(section);
    await screen.findByLabelText(label);
    expect(screen.queryByText(/\bM1\b/)).toBeNull();
  });
});
