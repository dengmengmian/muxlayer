import type {
  CostBasis,
  ProviderClearField,
  ProviderView,
} from "@/lib/bindings";
import type { UpdateProviderInput } from "@/types/provider";
import {
  isKnownMimoEndpointUrl,
  resolveKnownProviderEndpoints,
} from "@/data/providerPresets";
import { GENERATED_PROVIDER_CATALOG } from "@/data/generatedProviderCatalog";
import type { Tone } from "@/components/ui";
import { tileTone } from "@/lib/tiles";

export interface MappingRow {
  from: string;
  to: string;
}

/// 编辑中的供应商。列表类字段已解析，界面不再碰 JSON 字符串。
export interface ProviderDraft {
  name: string;
  type: string;
  baseUrl: string;
  anthropicBaseUrl: string;
  responsesBaseUrl: string;
  protocols: string[];
  requiresKey: boolean;
  /// null = 还没读出来。没读出来就绝不会写回，避免把已有密钥冲掉。
  keys: string[] | null;
  headers: string;
  timeout: string;
  autoCache: boolean;
  defaultModel: string;
  reasoningModel: string;
  models: string[];
  capabilities: Record<string, string[]>;
  contextWindows: Record<string, number>;
  mapping: MappingRow[];
}

export type DraftField = keyof ProviderDraft;

const CHAT = "openai_chat_completions";

function parseOr<T>(raw: string | null, empty: T, unreadable: () => void): T {
  if (!raw) return empty;
  try {
    return JSON.parse(raw) as T;
  } catch {
    unreadable();
    return empty;
  }
}

/// 存着的内容解析不了时按空显示，同时记下是哪一项：不改它就不会被覆盖。
export function readProvider(view: ProviderView): {
  draft: ProviderDraft;
  unreadable: DraftField[];
} {
  const unreadable: DraftField[] = [];
  const read = <T>(field: DraftField, raw: string | null, empty: T) =>
    parseOr(raw, empty, () => unreadable.push(field));
  const mapping = read<Record<string, string>>(
    "mapping",
    view.model_mapping,
    {}
  );
  const draft: ProviderDraft = {
    name: view.name,
    type: view.provider_type,
    baseUrl: view.base_url,
    anthropicBaseUrl: view.anthropic_base_url ?? "",
    responsesBaseUrl: view.responses_base_url ?? "",
    // 旧数据里协议可能是裸字符串而不是数组。
    protocols: view.protocol.startsWith("[")
      ? read("protocols", view.protocol, [CHAT])
      : [view.protocol],
    requiresKey: view.requires_api_key,
    keys: null,
    headers: view.extra_headers ?? "",
    timeout: String(view.timeout_seconds),
    autoCache: view.auto_cache_control ?? true,
    defaultModel: view.default_model,
    reasoningModel: view.reasoning_model ?? "",
    models: read("models", view.supported_models, []),
    capabilities: read("capabilities", view.model_capabilities, {}),
    contextWindows: read("contextWindows", view.model_context_windows, {}),
    mapping: Object.entries(mapping).map(([from, to]) => ({ from, to })),
  };
  return { draft, unreadable };
}

export const filledKeys = (keys: string[] | null): string[] =>
  (keys ?? []).map((key) => key.trim()).filter(Boolean);

function isSame(field: DraftField, a: ProviderDraft, b: ProviderDraft) {
  if (field === "keys" && a.keys && b.keys) {
    return (
      JSON.stringify(filledKeys(a.keys)) === JSON.stringify(filledKeys(b.keys))
    );
  }
  return JSON.stringify(a[field]) === JSON.stringify(b[field]);
}

export function changedFields(
  draft: ProviderDraft,
  base: ProviderDraft
): DraftField[] {
  return (Object.keys(draft) as DraftField[]).filter(
    (field) => !isSame(field, draft, base)
  );
}

/// 别处改了同一家供应商：没动过的项跟着更新，正在改的项保留。
export function rebase(
  draft: ProviderDraft,
  base: ProviderDraft,
  next: ProviderDraft
): ProviderDraft {
  const edited = changedFields(draft, base);
  return {
    ...next,
    ...Object.fromEntries(edited.map((field) => [field, draft[field]])),
  };
}

export type DraftErrors = Partial<Record<DraftField, string>>;

function isHeaderObject(raw: string): boolean {
  try {
    const value: unknown = JSON.parse(raw);
    return (
      typeof value === "object" &&
      value !== null &&
      !Array.isArray(value) &&
      Object.values(value).every((item) => typeof item === "string")
    );
  } catch {
    return false;
  }
}

/// 返回每个有问题的项对应的文案 key。
export function validate(draft: ProviderDraft): DraftErrors {
  const errors: DraftErrors = {};
  if (!draft.name.trim()) errors.name = "prov.error.required";
  if (!draft.baseUrl.trim()) errors.baseUrl = "prov.error.required";
  if (!draft.defaultModel.trim()) errors.defaultModel = "prov.error.required";
  if (!/^[1-9]\d*$/.test(draft.timeout.trim())) {
    errors.timeout = "prov.error.timeout";
  }
  if (draft.headers.trim() && !isHeaderObject(draft.headers)) {
    errors.headers = "prov.error.headers";
  }
  const names = draft.mapping.map((row) => row.from.trim());
  if (draft.mapping.some((row) => !row.from.trim() || !row.to.trim())) {
    errors.mapping = "prov.error.mapping_empty";
  } else if (new Set(names).size !== names.length) {
    errors.mapping = "prov.error.mapping_duplicate";
  }
  return errors;
}

export function keysValue(keys: string[] | null): string | null {
  const filled = filledKeys(keys);
  if (filled.length === 0) return null;
  return filled.length === 1 ? filled[0] : JSON.stringify(filled);
}

/// 只带改过的项；清空的项进 `clear_fields`，不能靠空字符串表达。
export function toUpdate(
  draft: ProviderDraft,
  base: ProviderDraft
): UpdateProviderInput {
  const input: UpdateProviderInput = {};
  const cleared: ProviderClearField[] = [];
  const setOrClear = <K extends ProviderClearField>(
    field: K,
    value: UpdateProviderInput[K] | null
  ) => {
    if (value == null) cleared.push(field);
    else input[field] = value;
  };
  const textOrNull = (value: string) => value.trim() || null;
  const jsonOrNull = (value: object) =>
    Object.keys(value).length > 0 ? JSON.stringify(value) : null;

  const write: Record<DraftField, () => void> = {
    name: () => (input.name = draft.name.trim()),
    type: () => (input.provider_type = draft.type),
    baseUrl: () => (input.base_url = draft.baseUrl.trim()),
    anthropicBaseUrl: () =>
      setOrClear("anthropic_base_url", textOrNull(draft.anthropicBaseUrl)),
    responsesBaseUrl: () =>
      setOrClear("responses_base_url", textOrNull(draft.responsesBaseUrl)),
    protocols: () => (input.protocol = JSON.stringify(draft.protocols)),
    requiresKey: () => (input.requires_api_key = draft.requiresKey),
    keys: () => setOrClear("api_key", keysValue(draft.keys)),
    headers: () => setOrClear("extra_headers", textOrNull(draft.headers)),
    timeout: () => (input.timeout_seconds = Number(draft.timeout)),
    autoCache: () => (input.auto_cache_control = draft.autoCache),
    defaultModel: () => (input.default_model = draft.defaultModel.trim()),
    reasoningModel: () =>
      setOrClear("reasoning_model", textOrNull(draft.reasoningModel)),
    models: () => setOrClear("supported_models", jsonOrNull(draft.models)),
    capabilities: () =>
      setOrClear("model_capabilities", jsonOrNull(draft.capabilities)),
    contextWindows: () =>
      setOrClear("model_context_windows", jsonOrNull(draft.contextWindows)),
    mapping: () =>
      setOrClear(
        "model_mapping",
        jsonOrNull(
          Object.fromEntries(
            draft.mapping.map((row) => [row.from.trim(), row.to.trim()])
          )
        )
      ),
  };
  changedFields(draft, base).forEach((field) => write[field]());
  if (cleared.length > 0) input.clear_fields = cleared;
  return input;
}

/// MiMo 的两种密钥对应两套地址。只在地址还是官方地址时跟着密钥换，不动手填的。
export function withKeys(draft: ProviderDraft, keys: string[]): ProviderDraft {
  const next = { ...draft, keys };
  if (draft.type !== "mimo") return next;
  const target = resolveKnownProviderEndpoints(
    draft.type,
    filledKeys(keys)[0],
    draft.baseUrl,
    draft.anthropicBaseUrl
  );
  if (!target) return next;
  const follows = (url: string) => !url || isKnownMimoEndpointUrl(url);
  return {
    ...next,
    baseUrl: follows(draft.baseUrl) ? target.baseUrl : draft.baseUrl,
    anthropicBaseUrl: follows(draft.anthropicBaseUrl)
      ? (target.anthropicBaseUrl ?? "")
      : draft.anthropicBaseUrl,
  };
}

/// 表格里要列的模型：支持列表，加上没写进列表的默认和推理模型。
export function listedModels(draft: ProviderDraft): string[] {
  return [
    ...new Set(
      [draft.defaultModel, draft.reasoningModel, ...draft.models]
        .map((model) => model.trim())
        .filter(Boolean)
    ),
  ];
}

export function removeModel(
  draft: ProviderDraft,
  model: string
): ProviderDraft {
  const without = <T>(record: Record<string, T>) =>
    Object.fromEntries(Object.entries(record).filter(([key]) => key !== model));
  return {
    ...draft,
    models: draft.models.filter((item) => item !== model),
    reasoningModel: draft.reasoningModel === model ? "" : draft.reasoningModel,
    capabilities: without(draft.capabilities),
    contextWindows: without(draft.contextWindows),
  };
}

export function catalogContextWindow(
  type: string,
  model: string
): number | undefined {
  const catalog = GENERATED_PROVIDER_CATALOG as unknown as Record<
    string,
    { models?: { id: string; contextWindow?: number }[] }
  >;
  return catalog[type]?.models?.find((item) => item.id === model)
    ?.contextWindow;
}

export const AVAILABILITY_TONE: Record<ProviderView["availability"], Tone> = {
  verified: "live",
  unverified: "neutral",
  verification_failed: "bad",
  missing_credentials: "warn",
  disabled: "neutral",
};

/// 常见供应商沿用原型里的色块：DeepSeek 蓝、Anthropic 橙、Kimi 紫、本机服务青。
const TYPE_TONES: Record<string, ReturnType<typeof tileTone>> = {
  deepseek: "blue",
  anthropic: "orange",
  kimi: "violet",
  moonshot: "violet",
  custom_openai_compatible: "teal",
};

export function providerTone(
  provider: ProviderView
): ReturnType<typeof tileTone> {
  return TYPE_TONES[provider.provider_type] ?? tileTone(provider.name);
}

/// 有专门说明的测试错误码；其余用通用说明加原文。
const EXPLAINED_CODES = [
  "missing_api_key",
  "invalid_api_key",
  "insufficient_balance",
  "rate_limited",
  "model_not_found",
  "region_blocked",
  "endpoint_not_found",
  "upstream_error",
  "dns_failed",
  "network_timeout",
  "connection_refused",
  "web_search_plugin_disabled",
  "unexpected_response",
  "some_keys_failed",
];

export function testErrorKey(code: string | null): string {
  return code && EXPLAINED_CODES.includes(code)
    ? `prov.test.${code}`
    : "prov.test.unknown";
}

const trimPrice = (value: number) => String(Number(value.toFixed(4)));

/// 「$2 / $8」= 每百万输入 / 输出；按次计价只有一个数。
export function priceText(basis: CostBasis): string {
  if (basis.unit === "usd_per_request") {
    return `$${trimPrice(basis.request_price ?? 0)}`;
  }
  return `$${trimPrice(basis.input_price ?? 0)} / $${trimPrice(basis.output_price ?? 0)}`;
}

/// 名字会出现在请求记录和统计里，重名就分不清是谁。
export function uniqueName(name: string, taken: string[]): string {
  const used = new Set(taken.map((item) => item.toLowerCase()));
  if (!used.has(name.toLowerCase())) return name;
  let suffix = 2;
  while (used.has(`${name} ${suffix}`.toLowerCase())) suffix += 1;
  return `${name} ${suffix}`;
}

export function matchesSearch(view: ProviderView, search: string): boolean {
  const needle = search.trim().toLowerCase();
  if (!needle) return true;
  return [
    view.name,
    view.provider_type,
    view.default_model,
    view.supported_models ?? "",
  ].some((text) => text.toLowerCase().includes(needle));
}
