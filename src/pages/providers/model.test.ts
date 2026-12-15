import { describe, expect, it } from "vitest";
import { provider } from "./fixtures";
import {
  listedModels,
  priceText,
  readProvider,
  rebase,
  removeModel,
  testErrorKey,
  toUpdate,
  uniqueName,
  validate,
  withKeys,
  type ProviderDraft,
} from "./model";

const base = readProvider(provider("a")).draft;
const edit = (patch: Partial<ProviderDraft>) =>
  toUpdate({ ...base, ...patch }, base);

describe("保存时只写改过的项", () => {
  it("没改就什么都不写", () => {
    expect(edit({})).toEqual({});
  });

  it("清空可选项用 clear_fields，不写空字符串", () => {
    expect(
      edit({
        reasoningModel: " ",
        anthropicBaseUrl: "",
        models: [],
        mapping: [],
        capabilities: {},
      })
    ).toEqual({
      clear_fields: [
        "anthropic_base_url",
        "reasoning_model",
        "supported_models",
        "model_capabilities",
        "model_mapping",
      ],
    });
  });

  it("密钥没读出来就绝不写回，读出来全删才是清空", () => {
    expect(edit({ name: "x" })).not.toHaveProperty("api_key");
    const loaded = { ...base, keys: ["k1", "k2"] };
    expect(toUpdate({ ...loaded, keys: ["k1", "  "] }, loaded)).toEqual({
      api_key: "k1",
    });
    expect(toUpdate({ ...loaded, keys: ["k1", "k3"] }, loaded)).toEqual({
      api_key: '["k1","k3"]',
    });
    expect(toUpdate({ ...loaded, keys: [] }, loaded)).toEqual({
      clear_fields: ["api_key"],
    });
    // 只多了个空输入框，不算修改。
    expect(toUpdate({ ...loaded, keys: ["k1", "k2", ""] }, loaded)).toEqual({});
  });
});

it("存着的内容解析不了时指出是哪项，没改它就不覆盖", () => {
  const { draft, unreadable } = readProvider(
    provider("a", { model_mapping: "{oops" })
  );
  expect(unreadable).toEqual(["mapping"]);
  expect(toUpdate({ ...draft, name: "n" }, draft)).toEqual({ name: "n" });
});

it("别处改了同一家：没动的跟着变，正在改的保留", () => {
  const next = readProvider(
    provider("a", { base_url: "https://new/v1", name: "别处改名" })
  ).draft;
  const merged = rebase({ ...base, name: "我改的" }, base, next);
  expect(merged.name).toBe("我改的");
  expect(merged.baseUrl).toBe("https://new/v1");
});

it("校验必填、超时、请求头和对照", () => {
  expect(validate(base)).toEqual({});
  expect(
    validate({
      ...base,
      name: "",
      timeout: "0",
      headers: "[1]",
      mapping: [
        { from: "a", to: "b" },
        { from: "a", to: "c" },
      ],
    })
  ).toEqual({
    name: "prov.error.required",
    timeout: "prov.error.timeout",
    headers: "prov.error.headers",
    mapping: "prov.error.mapping_duplicate",
  });
});

it("MiMo 换密钥类型时官方地址跟着换，手填的地址不动", () => {
  const mimo = {
    ...base,
    type: "mimo",
    baseUrl: "https://api.xiaomimimo.com/v1",
    anthropicBaseUrl: "",
  };
  expect(withKeys(mimo, ["tp-xxxx"]).baseUrl).toBe(
    "https://token-plan-cn.xiaomimimo.com/v1"
  );
  const own = { ...mimo, baseUrl: "https://my.proxy/v1" };
  expect(withKeys(own, ["tp-xxxx"]).baseUrl).toBe("https://my.proxy/v1");
});

it("模型表包含没写进列表的默认和推理模型；移除时连能力一起清", () => {
  expect(listedModels(base)).toEqual(["model-a", "model-r", "model-b"]);
  const removed = removeModel(base, "model-b");
  expect(removed.models).toEqual(["model-a"]);
  expect(removed.capabilities).toEqual({});
});

it("重名时自动加序号", () => {
  expect(uniqueName("DeepSeek", ["deepseek", "DeepSeek 2"])).toBe("DeepSeek 3");
});

it("不认识的错误码用通用说明", () => {
  expect(testErrorKey("invalid_api_key")).toBe("prov.test.invalid_api_key");
  expect(testErrorKey("brand_new")).toBe("prov.test.unknown");
});

it("按次计价只显示一个数", () => {
  const basis = {
    recorded_by: "realtime",
    source: "custom",
    price_id: "p",
    price_provider: "a",
    model: "m",
    model_pattern: "m",
    unit: "usd_per_request",
    input_price: null,
    output_price: null,
    cache_read_price: null,
    cache_write_price: null,
    request_price: 0.04,
    effective_from: null,
    retroactive: false,
    calculated_at: "",
  } as const;
  expect(priceText(basis)).toBe("$0.04");
  expect(
    priceText({
      ...basis,
      unit: "usd_per_1m_tokens",
      input_price: 2,
      output_price: 8.5,
    })
  ).toBe("$2 / $8.5");
});
