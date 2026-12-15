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
import { readText } from "@tauri-apps/plugin-clipboard-manager";
import * as api from "@/lib/api";
import { I18nProvider } from "@/lib/i18n";
import { fetchDetectAndPersistProviderModels } from "@/lib/providerAutoSetup";
import type {
  ClientChangePreview,
  ClientId,
  ClientRegistryEntry,
  ClientTestReport,
  RoutePrimaryChange,
} from "@/lib/bindings";
import { SetupPage } from "./Setup";

import { provider } from "./providers/fixtures";

vi.mock("@/lib/api");
vi.mock("@/lib/providerAutoSetup");
vi.mock("@tauri-apps/plugin-clipboard-manager", () => ({
  readText: vi.fn(),
  writeText: vi.fn(),
}));

const entry = (
  id: ClientId,
  name: string,
  patch: Partial<ClientRegistryEntry> = {}
): ClientRegistryEntry => ({
  id,
  display_name: name,
  description: "",
  icon: id,
  protocol: "openai_responses",
  connect_support: "supported",
  config_files: [],
  install: { state: "installed", program_path: null },
  supports_mcp: false,
  ...patch,
});
const preview: ClientChangePreview = {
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
          kind: "added",
          before: null,
          after: "http://127.0.0.1:9090/v1",
          is_secret: false,
        },
      ],
    },
  ],
  warnings: [],
  has_changes: true,
  fingerprint: "f1",
};
const passed = {
  verdict: "passed",
  steps: [],
} as unknown as ClientTestReport;
const rejected = {
  verdict: "failed",
  steps: [
    {
      step: "model_request",
      may_incur_cost: true,
      latency_ms: 1,
      outcome: {
        state: "failed",
        reason: "http_error",
        http_status: 401,
        error_code: null,
        detail: "上游说密钥无效",
      },
    },
  ],
} as unknown as ClientTestReport;

async function open() {
  localStorage.setItem("agentgate_locale", "zh");
  const router = createMemoryRouter(
    [
      { path: "/setup", element: <SetupPage /> },
      { path: "*", element: <p>别的页面</p> },
    ],
    { initialEntries: ["/setup"] }
  );
  await act(async () => {
    render(
      <I18nProvider>
        <RouterProvider router={router} />
      </I18nProvider>
    );
  });
}
const typeKey = (value: string) =>
  fireEvent.change(screen.getByLabelText("API 密钥"), { target: { value } });
const press = async (name: string) => {
  await act(async () => {
    fireEvent.click(screen.getByRole("button", { name }));
  });
};
async function connect(...tools: string[]) {
  await open();
  typeKey("sk-ant-test-0001");
  await press("下一步");
  for (const name of tools) {
    fireEvent.click(await screen.findByRole("checkbox", { name }));
  }
  await press("接通");
}

describe("首次引导", () => {
  beforeEach(() => {
    vi.resetAllMocks();
    vi.mocked(readText).mockResolvedValue("");
    vi.mocked(api.listClients).mockResolvedValue([
      entry("codex", "Codex"),
      entry("grok_build", "Grok Build"),
      entry("claude_code", "Claude Code", { protocol: "anthropic_messages" }),
      entry("gemini", "Gemini CLI", {
        install: { state: "not_installed", program_path: null },
      }),
    ]);
    vi.mocked(api.previewClientChange).mockResolvedValue(preview);
    vi.mocked(api.createProvider).mockResolvedValue({
      id: "p1",
    } as Awaited<ReturnType<typeof api.createProvider>>);
    vi.mocked(api.listProviders).mockResolvedValue([]);
    vi.mocked(api.previewRoutePrimaryChange).mockResolvedValue([]);
    vi.mocked(api.getGatewayStatus).mockResolvedValue({
      running: true,
    } as api.GatewayStatus);
    vi.mocked(fetchDetectAndPersistProviderModels).mockResolvedValue({
      models: ["m"],
      capabilitiesDetected: true,
    });
    vi.mocked(api.runClientConnectionTest).mockResolvedValue(passed);
  });

  it("认出密钥并默认隐藏，可以切换显示", async () => {
    await open();
    typeKey("sk-ant-test-0001");
    expect(screen.getByText(/看起来是 Anthropic/)).toBeInTheDocument();
    expect(screen.getByLabelText("API 密钥")).toHaveAttribute(
      "type",
      "password"
    );
    await press("显示密钥");
    expect(screen.getByLabelText("API 密钥")).toHaveAttribute("type", "text");
  });

  it("剪贴板里有密钥只提示，点了才填", async () => {
    vi.mocked(readText).mockResolvedValue("sk-ant-from-clipboard");
    await open();
    expect(await screen.findByText(/剪贴板里有一个/)).toBeInTheDocument();
    expect(screen.getByLabelText("API 密钥")).toHaveValue("");
    await press("用它");
    expect(screen.getByLabelText("API 密钥")).toHaveValue(
      "sk-ant-from-clipboard"
    );
  });

  it("读不到剪贴板时不影响填写", async () => {
    vi.mocked(readText).mockRejectedValue(new Error("denied"));
    await open();
    expect(screen.queryByText(/剪贴板里有一个/)).toBeNull();
    expect(screen.getByLabelText("API 密钥")).toBeInTheDocument();
  });

  it("认不出的密钥可以填自定义接口", async () => {
    vi.mocked(api.seedModelCapabilities).mockResolvedValue({ my: ["text"] });
    await open();
    typeKey("third-party-key");
    expect(screen.getByRole("button", { name: "下一步" })).toBeDisabled();
    fireEvent.change(screen.getByLabelText("供应商"), {
      target: { value: "custom_openai_compatible" },
    });
    fireEvent.change(screen.getByLabelText("接口地址"), {
      target: { value: "https://api.example.com/v1" },
    });
    fireEvent.change(screen.getByLabelText("默认模型"), {
      target: { value: "my" },
    });
    await press("下一步");
    fireEvent.click(await screen.findByRole("checkbox", { name: "Codex" }));
    await press("接通");
    await screen.findByRole("heading", { name: "接通了" });
    expect(api.createProvider).toHaveBeenCalledWith(
      expect.objectContaining({
        base_url: "https://api.example.com/v1",
        default_model: "my",
      })
    );
    expect(fetchDetectAndPersistProviderModels).not.toHaveBeenCalled();
  });

  it("没装的工具不列出，选之前能看到要改什么，没点之前不写文件", async () => {
    await open();
    typeKey("sk-ant-test-0001");
    await press("下一步");
    const codex = await screen.findByRole("checkbox", { name: "Codex" });
    expect(codex).not.toBeChecked();
    expect(screen.queryByText("Gemini CLI")).toBeNull();
    expect(screen.getAllByText(/127\.0\.0\.1:9090/)).not.toHaveLength(0);
    expect(screen.getByRole("button", { name: "接通" })).toBeDisabled();
    expect(api.createProvider).not.toHaveBeenCalled();
    expect(api.executeClientChange).not.toHaveBeenCalled();
  });

  it("全部走通才算接通，同一条线路只发一个真实请求", async () => {
    await connect("Codex", "Grok Build", "Claude Code");
    await screen.findByRole("heading", { name: "接通了" });
    expect(screen.getByText("claude")).toBeInTheDocument();
    expect(api.executeClientChange).toHaveBeenCalledTimes(3);
    // 工具已经指向网关，下次打开应用时网关不起来，工具就连不上。
    expect(api.updateGatewaySettings).toHaveBeenCalledWith({
      auto_start: true,
    });
    expect(
      vi.mocked(api.runClientConnectionTest).mock.calls.map(([id]) => id)
    ).toEqual(["codex", "claude_code"]);
  });

  it("验证没过不算接通，给出原因并能换密钥", async () => {
    vi.mocked(api.runClientConnectionTest).mockResolvedValue(rejected);
    await connect("Codex");
    expect(
      await screen.findByRole("heading", { name: "还差一步" })
    ).toBeInTheDocument();
    expect(screen.getByText("返回错误 401")).toBeInTheDocument();
    expect(screen.getByText("上游说密钥无效")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "换密钥" })).toBeInTheDocument();
  });

  it("读不到模型列表就停下，不去改工具的配置", async () => {
    vi.mocked(fetchDetectAndPersistProviderModels).mockRejectedValue({
      code: "X",
      message: "401",
    });
    await connect("Codex");
    await screen.findByText("401");
    expect(api.executeClientChange).not.toHaveBeenCalled();
    await press("不读列表，继续");
    await screen.findByRole("heading", { name: "接通了" });
    const models = screen.getByText("读取模型列表").closest("li")!;
    expect(within(models).getByText("已跳过")).toBeInTheDocument();
  });

  it("网关没起来就停下", async () => {
    vi.mocked(api.getGatewayStatus).mockResolvedValue({
      running: false,
    } as api.GatewayStatus);
    await connect("Codex");
    expect(await screen.findByText("网关没有运行起来")).toBeInTheDocument();
    expect(api.startGateway).toHaveBeenCalled();
    expect(api.updateGatewaySettings).not.toHaveBeenCalled();
    expect(api.executeClientChange).not.toHaveBeenCalled();
  });

  it("有一个工具写入失败就不算接通", async () => {
    vi.mocked(api.executeClientChange).mockRejectedValue({
      code: "X",
      message: "没有写权限",
    });
    await connect("Codex");
    expect(await screen.findByText("没有写权限")).toBeInTheDocument();
    expect(api.runClientConnectionTest).not.toHaveBeenCalled();
  });

  it("只替换没有可用首选的默认线路，配好的不动", async () => {
    const route = (patch: Partial<RoutePrimaryChange>) =>
      ({
        is_default: true,
        changed: true,
        blocked_code: null,
        version: "v",
        ...patch,
      }) as RoutePrimaryChange;
    vi.mocked(api.previewRoutePrimaryChange).mockResolvedValue([
      route({ profile_id: "空", from_availability: null }),
      route({ profile_id: "没密钥", from_availability: "missing_credentials" }),
      route({ profile_id: "在用", from_availability: "verified" }),
      route({ profile_id: "没验证", from_availability: "unverified" }),
    ]);
    await connect("Codex");
    await screen.findByRole("heading", { name: "接通了" });
    expect(api.applyRoutePrimaryChange).toHaveBeenCalledWith("p1", [
      { profile_id: "空", version: "v" },
      { profile_id: "没密钥", version: "v" },
    ]);
  });

  it("已经有同类供应商时另起名字，不换掉全局备用", async () => {
    vi.mocked(api.listProviders).mockResolvedValue([
      provider("old", {
        name: "Anthropic",
        provider_type: "anthropic",
        is_active: true,
      }),
    ]);
    await connect("Codex");
    await screen.findByRole("heading", { name: "接通了" });
    expect(api.createProvider).toHaveBeenCalledWith(
      expect.objectContaining({ name: "Anthropic 2" })
    );
    expect(api.setActiveProvider).not.toHaveBeenCalled();
  });

  it("自带的空白供应商直接填上密钥，不再多建一个", async () => {
    vi.mocked(api.listProviders).mockResolvedValue([
      provider("blank", {
        name: "Anthropic",
        provider_type: "anthropic",
        availability: "missing_credentials",
        is_active: true,
      }),
    ]);
    await connect("Codex");
    await screen.findByRole("heading", { name: "接通了" });
    expect(api.createProvider).not.toHaveBeenCalled();
    expect(api.updateProvider).toHaveBeenCalledWith("blank", expect.anything());
  });

  it("重试复用已建的供应商，不建第二个", async () => {
    vi.mocked(api.setActiveProvider).mockRejectedValueOnce({
      code: "X",
      message: "没写进去",
    });
    await connect("Codex");
    await screen.findByText("没写进去");
    await press("从这一步重试");
    await waitFor(() =>
      expect(
        screen.getByRole("heading", { name: "接通了" })
      ).toBeInTheDocument()
    );
    expect(api.createProvider).toHaveBeenCalledTimes(1);
    expect(api.updateProvider).toHaveBeenCalledWith("p1", expect.anything());
  });
});
