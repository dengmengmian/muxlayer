# Use Claude Code with DeepSeek through MuxLayer

中文：[让 Claude Code 使用 DeepSeek](./use-claude-code-with-deepseek-zh.md)

MuxLayer turns Claude Code's Anthropic Messages entry into a local model entry you control. Claude Code keeps sending Messages API requests, while MuxLayer routes them to DeepSeek with native pass-through or conversion, endpoint handling, model mapping, failover, request logs, and cost tracking.

## When to use this

Use this guide if you want:

- Claude Code to call DeepSeek models while keeping a one-click path back to the official config.
- A local alternative to single-client routers such as claude-code-router.
- One-click switching between the official Claude Code config and MuxLayer.
- A route profile that can later switch Claude Code between DeepSeek, MiMo, Anthropic, GitHub Copilot, Kimi, or another provider.

## Quick Setup

1. Download MuxLayer from [Releases](../../releases) and open the app.
2. Go to **Quick Setup** or **Providers**.
3. Add a DeepSeek provider and paste your DeepSeek API key.
4. Start the gateway from **Overview** or **Gateway**. The default client endpoint is `http://127.0.0.1:9090`.
5. Open **Clients** and click **Apply Config** on the Claude Code card.
6. Send a test message in Claude Code.
7. Confirm the request appears in MuxLayer **Logs** with the expected provider and route.

## What MuxLayer configures

| Claude Code side | MuxLayer side | DeepSeek side |
|---|---|---|
| Anthropic Messages API | `/v1/messages` local gateway route | DeepSeek Anthropic API (`https://api.deepseek.com/anthropic`, native pass-through) |
| Claude model names | Model Mapping or `muxlayer` virtual model (`agentgate` still works) | DeepSeek model IDs, recommended mapping defaults to `deepseek-flash` |
| Tool calls, Web Search and streaming | Protocol-aware routing and tracing | Native DeepSeek handling |

## DeepSeek native capabilities

- Claude Code passes through to DeepSeek's Anthropic-compatible endpoint; Web Search (`web_search_20250305`) is executed natively by DeepSeek.
- Recommended mapping defaults Claude models to `deepseek-flash`, matching DeepSeek's official Claude Code integration guide.
- When the active provider is DeepSeek, Apply Config also writes `CLAUDE_CODE_EFFORT_LEVEL=max` and `CLAUDE_CODE_AUTO_COMPACT_WINDOW=786432` to use the 1M context window without compacting too early; switching back to the official config restores them.
- `deepseek-flash` accepts images while `deepseek-v4-pro` does not process them. The gateway strips a `[1m]` model suffix (such as `deepseek-flash[1m]`) before forwarding to DeepSeek.

## Notes for claude-code-router users

MuxLayer is not a drop-in clone of claude-code-router. It is a desktop gateway that also supports Codex, Gemini CLI, OpenCode, provider failover, cost dashboards, diagnostics, request tracing, and one-click client config restore. If you only need a small Claude Code router, claude-code-router may be enough. If you want one local model entry for multiple AI agent clients, use MuxLayer.

## Third-party hosted DeepSeek-compatible models

If DeepSeek is served by a third-party MaaS or self-hosted endpoint with a different model ID such as `xopdeepseek41flash1017`, add it as an OpenAI-compatible provider: choose **Custom OpenAI Compatible**, set Base URL to the endpoint address (`/v1`, `/v2`, or the full `/chat/completions` URL), and set Default Model to the actual model ID. If the deployment also exposes an Anthropic-compatible endpoint, enable Anthropic Messages in Advanced settings and fill in its URL for native pass-through; otherwise Claude Code's Messages requests are converted to Chat Completions automatically.

## Troubleshooting

| Symptom | Check |
|---|---|
| Claude Code still calls the official endpoint | Re-open **Clients** and apply the Claude Code config again. |
| DeepSeek returns a model error | Check the provider default model and Model Mapping. |
| Tool calls fail | Check request logs and confirm the selected upstream supports tool calling. |
| Gateway is unreachable | Make sure MuxLayer is running on `127.0.0.1:9090`; `1420` is only the development UI port. |

## Related

- [Use Codex with DeepSeek](./use-codex-with-deepseek.md)
- [Use Claude Code with GitHub Copilot](./use-claude-code-with-github-copilot.md)
- [Main README](../README.md)
- [中文 README](../README_ZH.md)
