# 用 MuxLayer 让 Claude Code 使用 DeepSeek

English: [Use Claude Code with DeepSeek through MuxLayer](./use-claude-code-with-deepseek.md)

MuxLayer 把 Claude Code 原本发往 Anthropic Messages 的入口，变成你本地可控的模型入口。Claude Code 继续发 Messages API 请求，MuxLayer 在本地决定原生直连还是协议转换到 DeepSeek，附带 endpoint 处理、模型映射、故障转移、请求日志和成本统计。

## 什么时候用这个

如果你想：

- 让 Claude Code 调用 DeepSeek 模型，同时保留一键回退到官方配置的能力。
- 想要一个 claude-code-router 这类单客户端路由工具的本地替代方案。
- 在官方 Claude Code 配置和 MuxLayer 配置之间一键切换。
- 用一个 Route Profile，以后随时把 Claude Code 在 DeepSeek、MiMo、Anthropic、GitHub Copilot、Kimi 等 Provider 之间切换。

## 快速配置

1. 从 [Releases](../../releases) 下载 MuxLayer 并打开应用。
2. 进入 **快速配置** 或 **供应商**。
3. 添加 DeepSeek Provider，粘贴你的 DeepSeek API Key。
4. 在 **概览** 或 **网关** 启动网关。默认客户端端点是 `http://127.0.0.1:9090`。
5. 打开 **客户端**，在 Claude Code 卡片上点 **应用配置**。
6. 在 Claude Code 里发一条测试消息。
7. 确认请求出现在 MuxLayer 的 **日志** 里，Provider 和路由符合预期。

## MuxLayer 配置了什么

| Claude Code 侧 | MuxLayer 侧 | DeepSeek 侧 |
|---|---|---|
| Anthropic Messages API | `/v1/messages` 本地网关路由 | DeepSeek Anthropic API（`https://api.deepseek.com/anthropic`，原生直通） |
| Claude 模型名 | Model Mapping 或 `muxlayer` 虚拟模型（仍兼容 `agentgate`） | DeepSeek 模型 ID，默认推荐映射到 `deepseek-flash` |
| 工具调用、Web Search 和流式输出 | 协议感知路由和追踪 | DeepSeek 原生处理 |

## DeepSeek 原生能力

- Claude Code 通过 DeepSeek 的 Anthropic 兼容端点直通，Web Search（`web_search_20250305`）由 DeepSeek 服务端原生执行。
- 推荐映射默认把 Claude 模型映射到 `deepseek-flash`，与 DeepSeek 官方 Claude Code 接入文档一致。
- 当前激活 Provider 是 DeepSeek 时，应用配置会额外写入 `CLAUDE_CODE_EFFORT_LEVEL=max` 和 `CLAUDE_CODE_AUTO_COMPACT_WINDOW=786432`，启用 1M 上下文并避免过早自动压缩；切回官方配置时会还原。
- `deepseek-flash` 支持图片输入；`deepseek-v4-pro` 不处理图片。网关会在转发前去掉模型名里的 `[1m]` 限定后缀（如 `deepseek-flash[1m]`）。

## 给 claude-code-router 用户的说明

MuxLayer 不是 claude-code-router 的 drop-in 复刻。它是一个桌面控制台，同时支持 Codex、Gemini CLI、OpenCode，覆盖 Provider 故障转移、成本看板、诊断、请求追踪、一键还原客户端配置。

如果你只需要一个小巧的 Claude Code 路由工具，claude-code-router 就够了。如果你想要一个本地模型入口同时服务多个 AI agent 客户端，用 MuxLayer。

## 第三方部署的 DeepSeek 兼容模型

如果 DeepSeek 由第三方 MaaS 或自建服务提供、模型 ID 不是 `deepseek-flash`（例如 `xopdeepseek41flash1017`），按 OpenAI 兼容 Provider 接入：类型选 **自定义（Custom OpenAI Compatible）**，Base URL 填端点地址（支持 `/v1`、`/v2` 或完整 `/chat/completions` 地址），默认模型填实际模型 ID。如果该部署提供 Anthropic 兼容端点，可在高级设置里勾选 Anthropic Messages 并填写 URL 走原生直通；否则 Claude Code 的 Messages 请求会自动转换到 Chat Completions。

## 排查

| 现象 | 检查 |
|---|---|
| Claude Code 还在调用官方 endpoint | 回到 **客户端**，重新应用一次 Claude Code 配置。 |
| DeepSeek 返回模型错误 | 检查 Provider 的默认模型和 Model Mapping。 |
| 工具调用失败 | 看请求日志，确认所选上游支持工具调用。 |
| 网关无法连接 | 确认 MuxLayer 在 `127.0.0.1:9090` 上运行；`1420` 只是开发用的 UI 端口。 |

## 相关教程

- [让 Codex 使用 DeepSeek](./use-codex-with-deepseek-zh.md)
- [用 GitHub Copilot 订阅跑 Claude Code](./use-claude-code-with-github-copilot-zh.md)
- [English README](../README.md)
- [中文 README](../README_ZH.md)
