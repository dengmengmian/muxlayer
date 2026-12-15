# 用 MuxLayer 让 Codex 使用 DeepSeek

English: [Use Codex with DeepSeek through MuxLayer](./use-codex-with-deepseek.md)

MuxLayer 把 Codex 原本发往官方 Responses API 的入口，变成你本地可控的模型入口。Codex 继续发 Responses API 请求，MuxLayer 在本地决定转换协议或直连 DeepSeek，附带模型映射、故障转移、请求日志和成本统计。

## 什么时候用这个

如果你想：

- 让 Codex 调用 DeepSeek 模型，同时保留一键回退到官方配置的能力。
- 让 Codex 的 OpenAI Responses API 请求走 DeepSeek 原生 Responses API 直连，必要时自动回落到 Chat Completions 转换。
- 在官方 Codex 配置和 MuxLayer 配置之间一键切换。
- 用一个本地网关，以后随时把 Codex 从 DeepSeek 切到 MiMo、OpenAI、Kimi、GLM、DashScope 或其他 Provider。

## 快速配置

1. 从 [Releases](../../releases) 下载 MuxLayer 并打开应用。
2. 进入 **快速配置** 或 **供应商**。
3. 添加 DeepSeek Provider，粘贴你的 DeepSeek API Key。
4. 在 **概览** 或 **网关** 启动网关。默认客户端端点是 `http://127.0.0.1:9090`。
5. 打开 **客户端**，在 Codex 卡片上点 **应用配置**。
6. 在 Codex 里发一条测试消息。

MuxLayer 保留了原 Codex 配置的可恢复状态，你可以随时从 Codex 卡片切回官方。

## MuxLayer 配置了什么

| Codex 侧 | MuxLayer 侧 | DeepSeek 侧 |
|---|---|---|
| OpenAI Responses API | `/v1/responses` 本地网关路由 | DeepSeek Responses API 原生直连，必要时自动回落到 Chat Completions 转换 |
| Codex 模型名 | Model Mapping 或 `muxlayer` 虚拟模型（仍兼容 `agentgate`） | DeepSeek 模型 ID，如 `deepseek-flash` 或 `deepseek-v4-pro` |
| Codex 的工具和流式输出 | 协议转换和请求追踪 | DeepSeek 专属处理 |

## 工作原理

MuxLayer 的作用，是把 Codex 原本发往官方的 Responses API 入口变成本地模型入口，再由本地决定转换或直连到 DeepSeek。

常见路径是：

```text
Codex -> http://127.0.0.1:9090/v1/responses -> MuxLayer -> DeepSeek
```

你不需要长期手改 Codex 配置文件，也不需要在 DeepSeek、MiMo、OpenAI 等 Provider 之间来回改模型名。MuxLayer 会通过 Provider、Route Profile、Model Mapping 和 `muxlayer` 虚拟模型（仍兼容 `agentgate`）处理这些差异。

## DeepSeek 原生直通与自动回落

DeepSeek 官方已原生支持 Responses API，`deepseek-flash` 和 `deepseek-v4-pro` 都可用。MuxLayer 创建或更新官方 DeepSeek Provider 时会自动填入 Responses 端点 `https://api.deepseek.com`（网关实际请求 `https://api.deepseek.com/responses`）并启用 `openai_responses` 协议，默认直接原生直连，不再强制走协议转换。

直通前网关会做几项必要处理：

- **顶层工具提升**：Codex 新版把工具放在 `input` 的 `additional_tools` 项里，直通前会提升到顶层 `tools`，避免上游看不到工具。
- **图片模型过滤**：`deepseek-flash` 原生支持图片输入；`deepseek-v4-pro` 是纯文本模型，带图请求自动回落到转换路径，按现有策略剥离图片并注入提示。
- **工具翻译**：`deepseek-flash` 的 `web_search` 会改写为 DeepSeek 服务端工具 `deepseek_web_search`；`deepseek-v4-pro` 保留 `web_search` 原样。

命中以下情况会自动回落到协议转换，不会把请求打废：

- 目标模型不在上游 Responses API 支持列表内。
- 请求带了 DeepSeek 不接受的自定义工具（DeepSeek 仅接受 `apply_patch`），包括 Codex 放在 `functions` 命名空间里的 `exec`。
- `deepseek-v4-pro` 请求带了 `tool_search`（延迟加载仅 `deepseek-flash` 支持）。
- `deepseek-flash` 同时带 `tool_search` 和 `web_search`（DeepSeek 不允许两者并用）。

转换路径仍保留 DeepSeek 专属处理：`deepseek-v4-pro` 图片剥离并注入可解释提示；thinking 历史 reasoning 回填、schema 清洗、消息重排；`deepseek-flash` 保留图片输入。两个模型都支持 1M 上下文和 low / high / max 推理强度。

## 第三方部署的 DeepSeek 兼容模型

如果 DeepSeek 由第三方 MaaS 或自建服务提供，协议是 OpenAI Chat Completions（例如 `/v2/chat/completions`），且模型 ID 不是 `deepseek-flash`（例如 `xopdeepseek41flash1017`）：

1. 添加供应商时类型选 **自定义（Custom OpenAI Compatible）**，不要选 DeepSeek 官方预设。
2. Base URL 填端点地址（支持 `/v1`、`/v2` 或完整 `/chat/completions` 地址），默认模型填实际模型 ID。
3. 协议保持 OpenAI Chat Completions。Codex 的 Responses 请求会由网关转换到 Chat Completions；OpenAI 兼容客户端则直接透传。

## 排查

| 现象 | 检查 |
|---|---|
| Codex 还在调用官方 endpoint | 回到 **客户端**，重新应用一次 Codex 配置。 |
| DeepSeek 返回模型错误 | 检查 DeepSeek Provider 的默认模型和 Model Mapping。 |
| 网关无法连接 | 确认 MuxLayer 网关在 `127.0.0.1:9090` 上运行；`1420` 只是开发用的 UI 端口。 |
| 想恢复官方 Codex | 在 **客户端** 页用 Codex 卡片上的切回官方动作。 |

## 相关教程

- [让 Codex Desktop 使用第三方 API 并保留插件能力](./use-codex-desktop-with-third-party-api-and-plugins-zh.md)
- [让 Codex 使用小米 MiMo](./use-codex-with-mimo-zh.md)
- [English README](../README.md)
- [中文 README](../README_ZH.md)
