# Use Codex with DeepSeek through MuxLayer

中文：[让 Codex 使用 DeepSeek](./use-codex-with-deepseek-zh.md)

MuxLayer turns Codex's official Responses API entry into a local model entry you control. Codex keeps sending Responses API requests, while MuxLayer routes them to DeepSeek with protocol conversion or native pass-through, model mapping, failover, request logs, and cost tracking.

## When to use this

Use this guide if you want:

- Codex to call DeepSeek models while keeping a one-click path back to the official config.
- OpenAI Responses API requests from Codex passed through to DeepSeek's native Responses API, with automatic fallback to Chat Completions conversion.
- One-click switching between official Codex config and MuxLayer config.
- A local gateway that can later switch Codex from DeepSeek to MiMo, OpenAI, Kimi, GLM, DashScope, or another provider.

## Quick Setup

1. Download MuxLayer from [Releases](../../releases) and open the app.
2. Go to **Quick Setup** or **Providers**.
3. Add a DeepSeek provider and paste your DeepSeek API key.
4. Start the gateway from **Overview** or **Gateway**. The default client endpoint is `http://127.0.0.1:9090`.
5. Open **Clients** and click **Apply Config** on the Codex card.
6. Send a test message in Codex.

MuxLayer keeps the official Codex configuration restorable, so you can switch back from the Codex card when needed.

## What MuxLayer configures

| Codex side | MuxLayer side | DeepSeek side |
|---|---|---|
| OpenAI Responses API | `/v1/responses` local gateway route | DeepSeek Responses API native pass-through, falling back to Chat Completions conversion when needed |
| Codex model names | Model Mapping or `muxlayer` virtual model (`agentgate` still works) | DeepSeek model IDs such as `deepseek-flash` or `deepseek-v4-pro` |
| Codex tools and streaming | Protocol conversion and request tracing | Provider-specific DeepSeek handling |

## Chinese Notes / 中文说明

如果你搜索的是“Codex 使用 DeepSeek”“Codex 接入 DeepSeek”“DeepSeek 作为 Codex 后端”，MuxLayer 的作用是把 Codex 原本发往官方的 Responses API 入口变成本地模型入口，再由本地决定转换或直连到 DeepSeek。

常见路径是：

```text
Codex -> http://127.0.0.1:9090/v1/responses -> MuxLayer -> DeepSeek
```

你不需要长期手改 Codex 配置文件，也不需要在 DeepSeek、MiMo、OpenAI 等 Provider 之间来回改模型名。MuxLayer 会通过 Provider、Route Profile、Model Mapping 和 `muxlayer` 虚拟模型（仍兼容 `agentgate`）处理这些差异。

## DeepSeek native pass-through and automatic fallback

DeepSeek officially supports the Responses API for both `deepseek-flash` and `deepseek-v4-pro`. When MuxLayer creates or updates an official DeepSeek provider it fills in the Responses endpoint `https://api.deepseek.com` (the gateway calls `https://api.deepseek.com/responses`) and enables the `openai_responses` protocol, so requests go native by default instead of being forced through protocol conversion.

Before passing through, the gateway applies a few required adjustments:

- **Top-level tool hoisting**: newer Codex versions put tool definitions in an `additional_tools` item inside `input`; the gateway hoists them to top-level `tools` so the upstream sees them.
- **Vision-aware fallback**: `deepseek-flash` accepts image input natively. `deepseek-v4-pro` is text-only, so image requests fall back to conversion, which strips the image with an explicit notice.
- **Tool translation**: for `deepseek-flash`, `web_search` is rewritten to DeepSeek's server-side `deepseek_web_search` tool; `deepseek-v4-pro` keeps `web_search` as-is.

The gateway automatically falls back to protocol conversion (instead of failing the request) when:

- the target model is not on the upstream Responses API's supported list;
- the request carries a custom tool DeepSeek does not accept (`apply_patch` only), including Codex's `exec` nested inside a `functions` namespace;
- a `deepseek-v4-pro` request includes `tool_search` (deferred loading is only supported on `deepseek-flash`);
- a `deepseek-flash` request combines `tool_search` and `web_search` (DeepSeek does not allow both).

The conversion path keeps DeepSeek-specific handling: stripping images with a notice for `deepseek-v4-pro`, thinking-history reasoning backfill, schema cleaning, and message reordering, while `deepseek-flash` preserves images. Both models support a 1M context window and low / high / max reasoning effort.

## Third-party hosted DeepSeek-compatible models

If DeepSeek is served by a third-party MaaS or self-hosted endpoint using OpenAI Chat Completions (for example `/v2/chat/completions`) with a different model ID such as `xopdeepseek41flash1017`:

1. Add a provider of type **Custom OpenAI Compatible** rather than the official DeepSeek preset.
2. Set Base URL to the endpoint address (`/v1`, `/v2`, or the full `/chat/completions` URL) and Default Model to the actual model ID.
3. Keep the protocol on OpenAI Chat Completions. Codex's Responses requests are converted to Chat Completions by the gateway, while OpenAI-compatible clients pass through directly.

## Troubleshooting

| Symptom | Check |
|---|---|
| Codex still calls the official endpoint | Re-open **Clients** and apply the Codex config again. |
| DeepSeek returns a model error | Check the DeepSeek provider's default model and Model Mapping. |
| Gateway is unreachable | Make sure the MuxLayer gateway is running on `127.0.0.1:9090`; `1420` is only the development UI port. |
| You want to restore official Codex | Use the Codex card's switch-back action in **Clients**. |

## Related

- [Use Codex Desktop with third-party APIs and plugins](./use-codex-desktop-with-third-party-api-and-plugins.md)
- [Use Codex with Xiaomi MiMo](./use-codex-with-mimo.md)
- [Main README](../README.md)
- [中文 README](../README_ZH.md)
