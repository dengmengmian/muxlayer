import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import * as api from "@/lib/api";
import { I18nProvider } from "@/lib/i18n";
import { useLines } from "@/store/lines";
import type {
  RouteTemplatePreview,
  ToolConnectionTestResult,
} from "@/lib/bindings";
import type { RoutingConditions } from "@/types/route-profile";
import { CheckDialog } from "./CheckDialog";
import { ConditionsDialog } from "./ConditionsDialog";
import { TemplateDialog } from "./TemplateDialog";
import { line, member } from "./fixtures";

vi.mock("@/lib/api");

const show = (node: React.ReactNode) =>
  render(<I18nProvider>{node}</I18nProvider>);
const press = (name: string) =>
  fireEvent.click(screen.getByRole("button", { name }));
const fill = (label: string, value: string) =>
  fireEvent.change(screen.getByLabelText(label), { target: { value } });

beforeEach(() => {
  vi.resetAllMocks();
  localStorage.setItem("agentgate_locale", "zh");
});

describe("分流条件", () => {
  const open = (current: RoutingConditions = {}) => {
    const onSave = vi.fn();
    show(
      <ConditionsDialog
        target={{ providerName: "DeepSeek", current }}
        onSave={onSave}
        onClose={vi.fn()}
      />
    );
    return onSave;
  };

  it("常用项可以叠加", () => {
    const onSave = open();
    press("后台小请求");
    press("带图片");
    press("保存");
    expect(onSave).toHaveBeenCalledWith({
      model_name_match: ["haiku"],
      has_images: true,
    });
  });

  it("打开时带出已有条件，原样保存不丢字段", () => {
    const current: RoutingConditions = {
      model_name_match: ["sonnet", "opus"],
      has_tools: false,
      min_input_chars: 10,
      max_input_chars: 500,
      system_keywords: ["background"],
      model_override: "deepseek-flash",
    };
    const onSave = open(current);
    expect(screen.getByLabelText("模型名包含")).toHaveValue("sonnet, opus");
    press("保存");
    expect(onSave).toHaveBeenCalledWith(current);
  });

  it("中文逗号也能分隔", () => {
    const onSave = open();
    fill("模型名包含", "sonnet，opus");
    press("保存");
    expect(onSave).toHaveBeenCalledWith({
      model_name_match: ["sonnet", "opus"],
    });
  });

  it("最少大于最多时不能保存", () => {
    open();
    fill("最少字符", "500");
    fill("最多字符", "10");
    expect(screen.getByText("最少不能大于最多")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "保存" })).toBeDisabled();
  });

  it("清除后保存为空", () => {
    const onSave = open({ model_name_match: ["haiku"] });
    press("清除条件");
    expect(onSave).toHaveBeenCalledWith({});
  });
});

describe("分工模板", () => {
  const preview: RouteTemplatePreview = {
    template_id: "task_split",
    profile_ids: ["p1"],
    profile_names: ["默认"],
    roles: [
      {
        role: "main",
        provider_id: "a",
        provider_name: "A",
        is_local: false,
        routing_conditions: null,
        priority: 2,
      },
      {
        role: "background",
        provider_id: "b",
        provider_name: "B",
        is_local: false,
        routing_conditions: null,
        priority: 1,
      },
    ],
    warnings: ["will_enable_failover"],
    can_apply: true,
    can_rollback: false,
    switches_to_failover: true,
    versions: [{ profile_id: "p1", version: "v1" }],
  };
  const open = () => {
    const onApplied = vi.fn();
    useLines.setState({
      value: {
        lines: [line([member("a"), member("b")])],
        budget: "normal",
        unassigned_active: [],
      },
    });
    show(
      <TemplateDialog
        profileId="p1"
        providers={[
          { id: "a", name: "A" },
          { id: "b", name: "B" },
        ]}
        onClose={vi.fn()}
        onApplied={onApplied}
      />
    );
    return onApplied;
  };

  it("默认只改当前这条线路，写清楚影响哪条，带版本套用", async () => {
    vi.mocked(api.previewRouteTemplate).mockResolvedValue(preview);
    const onApplied = open();
    expect(await screen.findByText(/Responses 线路/)).toBeInTheDocument();
    expect(
      screen.getByRole("checkbox", { name: "同时用到其他线路" })
    ).not.toBeChecked();
    press("套用");
    await waitFor(() => expect(onApplied).toHaveBeenCalled());
    expect(api.applyRouteTemplate).toHaveBeenCalledWith(
      expect.objectContaining({
        apply_to_all_defaults: false,
        main_provider_id: "a",
        background_provider_id: "b",
        expected_versions: preview.versions,
      })
    );
  });

  it("选「和主对话一样」时明确传主对话那家，不被后端建议盖掉", async () => {
    vi.mocked(api.previewRouteTemplate).mockResolvedValue({
      ...preview,
      roles: [
        ...preview.roles,
        { ...preview.roles[1], role: "think", provider_id: "b" },
      ],
    });
    open();
    await waitFor(() =>
      expect(screen.getByLabelText("深度思考")).toHaveValue("b")
    );
    fill("深度思考", "");
    await waitFor(() =>
      expect(api.previewRouteTemplate).toHaveBeenLastCalledWith(
        expect.objectContaining({ think_provider_id: "a" })
      )
    );
  });

  it("后端说不能套用时说明原因并禁用", async () => {
    vi.mocked(api.previewRouteTemplate).mockResolvedValue({
      ...preview,
      roles: [],
      can_apply: false,
      warnings: ["need_local_provider"],
    });
    open();
    expect(
      await screen.findByText("还没有本机模型，先添加一个")
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "套用" })).toBeDisabled();
  });
});

describe("检查全部线路", () => {
  const result: ToolConnectionTestResult = {
    config_ok: null,
    gateway_ok: true,
    provider_ok: true,
    client_process_ok: null,
    client_processes: [],
    test_model: "m",
    test_protocol: "openai_responses",
    probes: [
      {
        protocol: "openai_responses",
        model: "m",
        path: "/v1/responses",
        ok: true,
        status_code: 200,
        error: null,
      },
    ],
    error_code: null,
    error: null,
  };

  it("点了才发请求；没检查的写没检查，不写正常", async () => {
    vi.mocked(api.testToolConnection).mockResolvedValue(result);
    show(<CheckDialog onClose={vi.fn()} />);
    expect(api.testToolConnection).not.toHaveBeenCalled();
    press("开始检查");
    expect(await screen.findByText("都能应答")).toBeInTheDocument();
    expect(screen.getByText("没检查")).toBeInTheDocument();
  });

  it("有一条不通就算有问题，带上原因", async () => {
    vi.mocked(api.testToolConnection).mockResolvedValue({
      ...result,
      provider_ok: false,
      probes: [{ ...result.probes[0], ok: false, error: "HTTP 401" }],
      error_code: "provider_probe_failed",
      error: "HTTP 401",
    });
    show(<CheckDialog onClose={vi.fn()} />);
    press("开始检查");
    expect(await screen.findByText("有问题，见下面")).toBeInTheDocument();
    expect(screen.getByText("HTTP 401")).toBeInTheDocument();
  });
});
