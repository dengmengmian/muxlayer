// 测试用的造数工具，只给 *.test 文件引用。
import type { ProviderView } from "@/lib/bindings";

export function provider(
  id: string,
  patch: Partial<ProviderView> = {}
): ProviderView {
  return {
    id,
    name: id.toUpperCase(),
    provider_type: "deepseek",
    base_url: "https://api.example.com/v1",
    masked_api_key: "sk-a****1111",
    default_model: "model-a",
    reasoning_model: "model-r",
    supported_models: '["model-a","model-b"]',
    model_mapping: '{"gpt-5.5":"model-a"}',
    extra_headers: null,
    anthropic_base_url: "https://api.example.com/anthropic",
    responses_base_url: null,
    protocol: '["openai_chat_completions"]',
    timeout_seconds: 120,
    status: "connected",
    availability: "verified",
    last_verified_at: null,
    last_verify_error_code: null,
    requires_api_key: true,
    supports_vision: null,
    auto_cache_control: true,
    supports_cache: null,
    model_capabilities: '{"model-b":["text"]}',
    provider_quirks: null,
    body_filter_enabled: null,
    thinking_rectifier_enabled: null,
    error_mapper_enabled: null,
    model_degradation_chain: null,
    model_context_windows: null,
    enabled: true,
    is_active: false,
    created_at: "",
    updated_at: "",
    ...patch,
  };
}
