<p align="center">
  <img src="docs/logo.svg" width="128" height="128" alt="MuxLayer Logo">
</p>

<h1 align="center">MuxLayer</h1>

<p align="center">
  <b>本地 AI 网关、网络中心与桌面工具箱。</b><br>
  路由模型请求、接管并观测网络流量，把常用桌面工具放在手边 —— 全部在本机完成。
</p>

<p align="center">
  Codex · Claude Code · Gemini CLI · OpenCode · Kimi CLI · Grok Build · DeepSeek Harness · CodeLeveler<br>
  ↓<br>
  <b>MuxLayer</b><br>
  ↓<br>
  DeepSeek · Kimi · MiMo · OpenAI · Anthropic · OpenRouter · OrcaRouter · Ollama · 25+ 家模型供应商
</p>

<p align="center">
  <a href="https://github.com/dengmengmian/muxlayer/releases"><img src="https://img.shields.io/github/v/release/dengmengmian/muxlayer?style=flat-square&color=blue" alt="Release"></a>
  <a href="https://github.com/dengmengmian/muxlayer/stargazers"><img src="https://img.shields.io/github/stars/dengmengmian/muxlayer?style=flat-square&cacheSeconds=3600" alt="Stars"></a>
  <a href="https://github.com/dengmengmian/muxlayer/releases"><img src="https://img.shields.io/github/downloads/dengmengmian/muxlayer/total?style=flat-square&color=green&cacheSeconds=3600" alt="Downloads"></a>
  <a href="./LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue?style=flat-square" alt="License"></a>
</p>

<p align="center">
  <a href="./README.md">English</a> · <a href="https://github.com/dengmengmian/muxlayer/releases">下载安装</a> · <a href="#快速开始">快速开始</a> · <a href="./docs/full-reference-zh.md">完整参考</a> · <a href="https://github.com/dengmengmian/muxlayer/discussions">💬 社区讨论</a>
</p>

<p align="center">
  <img src="docs/demo-header-v2.gif" width="800" alt="MuxLayer 在本地网关截获 Claude Code、Codex、Gemini CLI 的请求，在 25+ 家模型供应商之间转换、直连、路由或故障转移，并在本地追踪每一次请求">
</p>

MuxLayer 是桌面端的本地 AI 与网络控制层。作为 AI 网关，请求先进入一个受控入口，再由 MuxLayer 在 25+ 家模型供应商之间完成路由、协议转换、原生直连、故障转移和记录。网络中心提供代理配置与订阅、规则分流、DNS 策略、应用级流量控制、连接与进程观测，以及系统代理、透明应用代理或原生 TUN 接管与恢复保护。内置桌面工具还包括剪贴板历史、可标注并固定到屏幕的区域截图，以及防休眠。

## 为什么用 MuxLayer

- **客户端不用换：** 继续使用 Codex、Claude Code、Gemini CLI、OpenCode 和 AtomCode，并支持一键恢复原配置。
- **模型路径由你决定：** 按路由策略把请求发到指定 Provider 和模型，需要时自动完成协议转换。
- **每次请求都看得见：** 首页线路图按真实请求显示每个工具现在由谁应答；点开一条请求就能看到每次尝试、切换原因、Token、花费和上游错误。
- **网络接管与观测：** 导入订阅、节点链接、Outline 密钥、Clash YAML 或 MuxLayer 链接；按应用设置分流、阻止、限速和流量配额；查看连接、进程、HTTP 请求与 AI 链路；通过本地代理入口、系统代理、macOS 透明应用代理或原生 TUN 接管流量，恢复保护不会触碰第三方 VPN 与路由。
- **内置桌面工具：** 剪贴板历史（`⌃⌘V` / `Ctrl+Alt+V`）、可标注并固定到屏幕的区域截图（`⌃⌘A` / `Ctrl+Alt+A`，默认关闭），以及长时间 AI 任务的防休眠。

MuxLayer 不是托管 API 分发平台，也不是普通代理，而是位于应用、模型 API 与网络流量之间的本地桌面控制层。

## 快速开始

1. [下载 MuxLayer](https://github.com/dengmengmian/muxlayer/releases) 并打开。
2. 按首次设置引导操作，或打开 **供应商**，粘贴 Provider API Key。
3. 启动网关，默认端点是 `http://127.0.0.1:9090`。
4. 打开 **线路**，点 **接入工具**，应用 Codex、Claude Code、OpenCode、Gemini CLI 或 AtomCode 配置。
5. 打开 **网络**，导入订阅或 Clash 配置，检查规则和 DNS，并选择流量接管方式。
6. 可选：在 **设置** 中启用桌面截图和剪贴板历史。

发出一条测试请求，再打开 **请求** 查看命中的供应商、模型、状态、延迟和花费。一次请求合并成一行，行内详情可看每次尝试和切换原因。原客户端配置随时可以恢复。

## 能做什么

| 能力 | 作用 |
|---|---|
| 协议转换 | 让 Responses、Chat Completions、Anthropic Messages 请求接入上游所需的协议。 |
| 路由与故障转移 | 按路由配置、条件、健康状态、冷却状态和候选顺序选择 Provider。 |
| 请求追踪 | 线路图、请求和用量都来自真实流量：实际由谁应答、每次尝试、切换原因、上游错误、Token 和成本。 |
| 会话亲和 | 让多轮对话继续使用最初命中的 Provider，必要时仍可被覆盖。 |
| 本地模型与预算 | 发现 Ollama / LM Studio，并可选地限制每日花费。 |
| 网络中心 | 导入订阅与配置；管理节点、策略组、规则、DNS 和配置；可按应用设置智能分流、直连、固定出口、自定义规则、阻止、限速、并发和流量配额；观测连接、进程、HTTP 请求和 AI 链路；支持本地代理入口、系统代理、macOS 透明应用代理和原生 TUN 接管与恢复保护。 |
| 桌面截图 | 默认关闭。按 `⌃⌘A`（macOS）或 `Ctrl+Alt+A`（Windows）框选区域，可标注、复制、另存或固定到屏幕。支持快捷键冲突检测、自动识别窗口、放大镜、截入指针、记住标注样式和保存选项。 |
| 剪贴板历史 | 按 `⌃⌘V`（macOS）或 `Ctrl+Alt+V`（Windows）搜索、收藏和粘贴历史内容。 |
| 防休眠 | 在 macOS 和 Windows 上防止长时间任务被系统自动休眠打断。 |

剪贴板历史默认开启，内容以明文保存在本机，可能包含复制的密码和密钥。可在「设置 → 剪贴板 → 打开剪贴板设置」中关闭记录、排除应用或清理历史。macOS 自动粘贴需要辅助功能权限。

## 界面截图

![MuxLayer 桌面端总览](docs/screenshots/dashboard-zh.png)

## 支持的客户端和 Provider

**客户端：** Codex · Claude Code · Gemini CLI · OpenCode · AtomCode · Kimi CLI · Grok Build · DeepSeek Harness · CodeLeveler · Cursor / Continue / Cline

**Provider：** OpenAI · Anthropic · DeepSeek · Kimi · MiMo · Gemini · OpenRouter · OrcaRouter · Groq · Mistral · Ollama · LM Studio · 以及 25+ 家模型供应商。

完整能力矩阵见[完整 Provider 兼容表](./docs/full-reference-zh.md#支持的-provider)，具体接入方式见[使用指南](./docs/full-reference-zh.md#使用指南)。

<details>
<summary>全部支持的 Provider</summary>

<!-- PROVIDER_CATALOG_TABLE:START -->
| Provider | 类型 | 原生协议 | 专属处理 |
|---|---|---|---|
| 小米 MiMo | `mimo` | Chat + Anthropic | 多轮 `reasoning_content` 回环、`tp-*` host 按区域自动切换、思考态剥 temperature、tool_choice 非 auto 剥除、omni web_search 剥除、web_search builtin 按矩阵翻译、Web Search Plugin 自动降级 / 重试 |
| DeepSeek | `deepseek` | Chat + Responses + Anthropic | 原生 Responses / Anthropic 直通；deepseek-flash 保留图片输入，deepseek-v4-pro 剥离图片并注入可解释提示；low/high/max 推理强度；转换路径下 deepseek-flash 的 web_search 转为 deepseek_web_search；thinking 历史 reasoning 回填、schema 清洗、消息重排 |
| Anthropic（Claude） | `anthropic` | Anthropic | `tool_use`/`tool_result`、`input_schema`、thinking budget、原生 cache_control |
| GitHub Copilot | `copilot` | Chat + Anthropic | GitHub token → Copilot bearer 交换、`x-initiator` 计费分类、Claude 模型 dash→dot 归一化 |
| OpenAI | `openai` | Chat + Responses | 无（Responses 透传或 Chat 转换） |
| Google Gemini | `google_gemini` | Chat | 无 |
| Kimi / Moonshot | `kimi` | Chat + Anthropic | `web_search` → `builtin_function`/`$web_search`；K3 使用 `reasoning_effort:max`（不用 K2 的 `thinking` 参数）；Coding 模型保留 thinking 开关控制 |
| MiniMax | `minimax` | Chat | 去 reasoning_effort / response_format、`<think>` 提取 |
| 智谱 GLM | `glm` | Chat | 通用 |
| 通义千问 DashScope | `dashscope` | Chat | 通用 |
| 硅基流动 SiliconFlow | `siliconflow` | Chat | 通用 |
| 火山引擎（豆包） | `volcengine` | Chat | 通用 |
| 百川 | `baichuan` | Chat | 通用 |
| 阶跃星辰 StepFun | `stepfun` | Chat | 通用 |
| 商汤日日新 SenseNova | `sensenova` | Chat | 清理 strict:null / response_format / 非 function 工具,合并 system 消息 |
| 零一万物 Yi | `yi` | Chat | 通用 |
| 魔搭 ModelScope | `modelscope` | Chat | 通用 |
| xAI（Grok） | `xai` | Chat | 通用 |
| Mistral | `mistral` | Chat | 通用 |
| Groq | `groq` | Chat | 通用 |
| Together | `together` | Chat | 通用 |
| Fireworks | `fireworks` | Chat | 通用 |
| Cerebras | `cerebras` | Chat | 通用 |
| Perplexity | `perplexity` | Chat | 通用 |
| Cohere | `cohere` | Chat | 通用 |
| OpenRouter | `openrouter` | Chat | 无 |
| OrcaRouter | `orcarouter` | Chat | 无 |
| 自定义 | `custom_openai_compatible` | Chat | 无（Base URL 用户自己填） |
<!-- PROVIDER_CATALOG_TABLE:END -->

</details>

### OrcaRouter

OrcaRouter 是一级 Provider，不需要按自定义端点手动配。

- Base URL `https://api.orcarouter.ai/v1` 自动填好。
- 粘贴 `sk-orca-` 开头的 key 会被自动识别，快速添加里直接显示「已识别：OrcaRouter」。
- 模型列表实时从 OrcaRouter 拉取，不在本地固化一份过期清单。
- 默认模型 `orcarouter/auto`，由 OrcaRouter 按请求挑选够用且最便宜的模型。

还没有账号？[去拿一个 OrcaRouter API key](https://www.orcarouter.ai/ref/ref_01f91b655d7975ab01ae) —— 推广链接，通过它注册产生的用量 MuxLayer 会有分成。

## 安装

| 平台 | 安装包 |
|---|---|
| macOS Apple 芯片 | [MuxLayer 2.0.22](https://github.com/dengmengmian/muxlayer/releases/download/v2.0.22/MuxLayer_2.0.22_aarch64.dmg) |
| macOS Intel 芯片 | [MuxLayer 2.0.22](https://github.com/dengmengmian/muxlayer/releases/download/v2.0.22/MuxLayer_2.0.22_x64.dmg) |
| Windows 10 / 11 | [MuxLayer 2.0.22](https://github.com/dengmengmian/muxlayer/releases/download/v2.0.22/MuxLayer_2.0.22_x64-setup.exe) |
| Debian / Ubuntu | [MuxLayer 2.0.22](https://github.com/dengmengmian/muxlayer/releases/download/v2.0.22/MuxLayer_2.0.22_amd64.deb) |
| 其他 Linux 发行版 | [MuxLayer 2.0.22](https://github.com/dengmengmian/muxlayer/releases/download/v2.0.22/MuxLayer_2.0.22_amd64.AppImage) |

macOS 也可以用 Homebrew：

```bash
brew install --cask dengmengmian/tap/muxlayer
```

**Windows：** 当前安装包未做代码签名，首次安装时 SmartScreen 可能发出警告，详见[安装与构建说明](./docs/full-reference-zh.md#安装与构建)。

通过旧 `agentgate` cask 安装的用户仍可继续升级并获得同一个 MuxLayer 应用；新安装统一使用 `muxlayer`。

## 文档

- [完整参考](./docs/full-reference-zh.md)
- [Codex Desktop 第三方 API 与插件兼容](./docs/use-codex-desktop-with-third-party-api-and-plugins-zh.md)
- [Codex + DeepSeek](./docs/use-codex-with-deepseek-zh.md)
- [Codex + 小米 MiMo](./docs/use-codex-with-mimo-zh.md)
- [Claude Code + DeepSeek](./docs/use-claude-code-with-deepseek-zh.md)
- [Claude Code + GitHub Copilot](./docs/use-claude-code-with-github-copilot-zh.md)
- [Gemini CLI](./docs/use-gemini-cli-with-muxlayer-zh.md)
- [OpenCode](./docs/use-opencode-with-muxlayer-zh.md)
- [本地模型](./docs/use-local-models-with-muxlayer-zh.md)

## 开源工具组合

MuxLayer 属于一套小型 AI 开发工具组合：

- [CodeLeveler](https://github.com/dengmengmian/CodeLeveler)：在终端中理解、修改、运行并验证代码。
- [ReviewGate](https://github.com/dengmengmian/ReviewGate)：审查代码改动并筛出高置信问题。

## 开发

```bash
pnpm install
pnpm tauri dev
```

```bash
pnpm brand:check
pnpm test:run
pnpm build
```

## 社区

- 问题和安装帮助：[Discussions](https://github.com/dengmengmian/muxlayer/discussions)
- Bug 和 Provider 请求：[Issues](https://github.com/dengmengmian/muxlayer/issues)
- 贡献指南：[CONTRIBUTING.md](./CONTRIBUTING.md)

## 兼容说明

MuxLayer 原名 AgentGate。现有桌面更新身份、数据目录和历史无界面命名继续兼容。

## License

MIT
