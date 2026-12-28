<p align="center">
  <img src="docs/logo.svg" width="128" height="128" alt="MuxLayer Logo">
</p>

<h1 align="center">MuxLayer</h1>

<p align="center">
  <b>The local AI gateway, network center, and desktop toolkit.</b><br>
  Route model requests, control and observe your network, and keep everyday tools close — all on your device.
</p>

<p align="center">
  Codex · Claude Code · Gemini CLI · OpenCode · Kimi CLI · Grok Build · DeepSeek Harness · CodeLeveler<br>
  ↓<br>
  <b>MuxLayer</b><br>
  ↓<br>
  DeepSeek · Kimi · MiMo · OpenAI · Anthropic · OpenRouter · OrcaRouter · Ollama · 25+ model providers
</p>

<p align="center">
  <a href="https://github.com/dengmengmian/muxlayer/releases"><img src="https://img.shields.io/github/v/release/dengmengmian/muxlayer?style=flat-square&color=blue" alt="Release"></a>
  <a href="https://github.com/dengmengmian/muxlayer/stargazers"><img src="https://img.shields.io/github/stars/dengmengmian/muxlayer?style=flat-square&cacheSeconds=3600" alt="Stars"></a>
  <a href="https://github.com/dengmengmian/muxlayer/releases"><img src="https://img.shields.io/github/downloads/dengmengmian/muxlayer/total?style=flat-square&color=green&cacheSeconds=3600" alt="Downloads"></a>
  <a href="./LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue?style=flat-square" alt="License"></a>
</p>

<p align="center">
  <a href="./README_ZH.md">中文</a> · <a href="https://github.com/dengmengmian/muxlayer/releases">Download</a> · <a href="#quick-start">Quick Start</a> · <a href="./docs/full-reference.md">Full Reference</a> · <a href="https://github.com/dengmengmian/muxlayer/discussions">💬 Discussions</a>
</p>

<p align="center">
  <img src="docs/demo-header-v2.gif" width="800" alt="MuxLayer intercepts requests from Claude Code, Codex, and Gemini CLI at a local gateway — converting, passing through, routing, or failing over across 25+ model providers, with every request traced live">
</p>

MuxLayer is a local control layer for AI and network traffic on the desktop. As an AI gateway, requests enter through one controlled endpoint, then MuxLayer routes, converts, passes through, fails over, and records what happened across 25+ model providers. Its Network Center manages proxy profiles and subscriptions, rule-based routing, DNS policies, per-app traffic controls, connection and process observation, and system proxy, transparent app proxy, or native TUN takeover with recovery protection. Built-in desktop tools include clipboard history, region screenshots with markup and pin-to-screen, and keep-awake.

## Why MuxLayer

- **Keep your clients:** Continue using Codex, Claude Code, Gemini CLI, OpenCode, and AtomCode with one-click config restore.
- **Choose the model path:** Route each request to the provider and model you want, with protocol conversion when needed.
- **See every request:** The home route map shows who answers for each tool from real requests. Open one request to inspect every attempt, switch reason, token usage, cost, and upstream errors.
- **Control and observe your network:** Import subscriptions, node links, Outline keys, Clash YAML, or MuxLayer links; set per-app routing, blocking, rate, and quota policies; inspect connections, processes, HTTP requests, and AI paths; take over traffic through local proxy entry points, system proxy, the macOS transparent app proxy, or native TUN — with recovery protection that leaves third-party VPNs and routes untouched.
- **Desktop tools built in:** Clipboard history (`⌃⌘V` / `Ctrl+Alt+V`), region screenshots with annotation and pin-to-screen (`⌃⌘A` / `Ctrl+Alt+A`, off by default), and keep-awake for long-running AI tasks.

MuxLayer is not a hosted API reseller or a generic proxy. It is a local-first desktop control layer between your apps, model APIs, and network traffic.

## Quick Start

1. [Download MuxLayer](https://github.com/dengmengmian/muxlayer/releases) and open it.
2. Follow the first-run setup, or open **Providers**, and paste a provider API key.
3. Start the gateway. The default endpoint is `http://127.0.0.1:9090`.
4. Open **Model paths** and click **Connect tool** to apply the Codex, Claude Code, OpenCode, Gemini CLI, or AtomCode configuration.
5. Open **Network** to import a subscription or Clash config, review rules and DNS, and choose a traffic capture mode.
6. Optional: enable desktop screenshots and clipboard history in **Settings**.

Send a test request, then open **Request logs** to see the selected provider, model, status, latency, and cost. Each request is merged into a single row; its inline detail shows every attempt and switch reason. The original client configuration can be restored at any time.

## What it handles

| Capability | What it gives you |
|---|---|
| Protocol conversion | Responses, Chat Completions, and Anthropic Messages can meet the upstream protocol they need. |
| Routing and failover | Select providers by route profile, conditions, health, cooldown, and fallback order. |
| Request tracing | Route map, requests, and usage built from real traffic: who actually answered, every attempt, switch reasons, upstream errors, tokens, and cost. |
| Session affinity | Keep multi-turn conversations on the provider that started them, unless an override is required. |
| Local models and budgets | Discover Ollama / LM Studio endpoints and optionally gate daily spend. |
| Network Center | Import subscriptions and configs; manage nodes, policy groups, rules, DNS, and profiles; set per-app policies including smart routing, direct, fixed exit, custom rules, block, rate, connection, and quota limits; observe connections, processes, HTTP requests, and AI paths; capture traffic via local proxy entry points, system proxy, macOS transparent app proxy, or native TUN with recovery protection. |
| Desktop screenshots | Off by default. Press `⌃⌘A` on macOS or `Ctrl+Alt+A` on Windows to select a region, annotate, copy, save, or pin it to the screen. Includes shortcut conflict detection, window detection, magnifier, pointer capture, markup style memory, and save options. |
| Clipboard history | Press `⌃⌘V` on macOS or `Ctrl+Alt+V` on Windows to search, favorite, and paste previous clips. |
| Keep-awake | Prevents automatic sleep during long-running tasks on macOS and Windows. |

Clipboard history is on by default. Clips are stored unencrypted on this device and may include copied passwords and API keys. Go to **Settings → Clipboard → Open clipboard settings** to turn off recording, exclude apps, or clear history. Automatic paste on macOS requires Accessibility permission.

## Interface screenshots

![MuxLayer desktop overview](docs/screenshots/dashboard-en.png)

## Supported clients and providers

**Clients:** Codex · Claude Code · Gemini CLI · OpenCode · AtomCode · Kimi CLI · Grok Build · DeepSeek Harness · CodeLeveler · Cursor / Continue / Cline

**Providers:** OpenAI · Anthropic · DeepSeek · Kimi · MiMo · Gemini · OpenRouter · OrcaRouter · Groq · Mistral · Ollama · LM Studio · and 25+ model providers.

See the [full provider compatibility matrix](./docs/full-reference.md#supported-providers) and the [usage guides](./docs/full-reference.md#usage-guide).

<details>
<summary>All supported providers</summary>

<!-- PROVIDER_CATALOG_TABLE:START -->
| Provider | Type | Native Protocols | Provider-Specific Handling |
|---|---|---|---|
| Xiaomi MiMo | `mimo` | Chat + Anthropic | Multi-turn `reasoning_content` round-trip, region-aware `tp-*` host auto-routing, temperature strip in thinking mode, tool_choice non-auto strip, omni web_search strip, web_search builtin gated by matrix, Web Search Plugin auto-degrade / retry |
| DeepSeek | `deepseek` | Chat + Responses + Anthropic | Native Responses + Anthropic pass-through; deepseek-flash preserves image inputs while deepseek-v4-pro strips them with a notice; low/high/max reasoning effort; web_search converts to deepseek_web_search on deepseek-flash; thinking-history reasoning backfill, schema cleaning, message reordering |
| Anthropic (Claude) | `anthropic` | Anthropic | `tool_use`/`tool_result`, `input_schema`, thinking budget, native cache_control |
| GitHub Copilot | `copilot` | Chat + Anthropic | GitHub token → Copilot bearer exchange, `x-initiator` billing classification, Claude model dash→dot normalization |
| OpenAI | `openai` | Chat + Responses | None (Responses passthrough or Chat conversion) |
| Google Gemini | `google_gemini` | Chat | None |
| Kimi / Moonshot | `kimi` | Chat + Anthropic | `web_search` → `builtin_function`/`$web_search`; K3 uses `reasoning_effort:max` (no K2 `thinking` param); coding models keep thinking on/off control |
| MiniMax | `minimax` | Chat | Strip reasoning_effort / response_format, `<think>` extraction |
| GLM (Zhipu) | `glm` | Chat | Generic |
| DashScope (Qwen) | `dashscope` | Chat | Generic |
| SiliconFlow | `siliconflow` | Chat | Generic |
| Volcengine (Doubao) | `volcengine` | Chat | Generic |
| Baichuan | `baichuan` | Chat | Generic |
| StepFun | `stepfun` | Chat | Generic |
| SenseNova | `sensenova` | Chat | Drops null strict / response_format / non-function tools, merges system messages |
| Yi (01.AI) | `yi` | Chat | Generic |
| ModelScope | `modelscope` | Chat | Generic |
| xAI (Grok) | `xai` | Chat | Generic |
| Mistral | `mistral` | Chat | Generic |
| Groq | `groq` | Chat | Generic |
| Together | `together` | Chat | Generic |
| Fireworks | `fireworks` | Chat | Generic |
| Cerebras | `cerebras` | Chat | Generic |
| Perplexity | `perplexity` | Chat | Generic |
| Cohere | `cohere` | Chat | Generic |
| OpenRouter | `openrouter` | Chat | None |
| OrcaRouter | `orcarouter` | Chat | None |
| Custom | `custom_openai_compatible` | Chat | None (set Base URL yourself) |
<!-- PROVIDER_CATALOG_TABLE:END -->

</details>

### OrcaRouter

OrcaRouter is a first-class provider, not a custom endpoint you configure by hand.

- Base URL `https://api.orcarouter.ai/v1` is filled in for you.
- Keys starting with `sk-orca-` are detected on paste — Quick Add shows `Detected: OrcaRouter`.
- The model list is fetched live from OrcaRouter, so MuxLayer never pins a stale copy.
- `orcarouter/auto` is the default model: OrcaRouter picks the cheapest capable model per request.

No account yet? [Get an OrcaRouter API key](https://www.orcarouter.ai/ref/ref_01f91b655d7975ab01ae) — referral link, MuxLayer receives a share of usage from signups through it.

## Install

| Platform | Package |
|---|---|
| macOS Apple Silicon | [MuxLayer 2.0.22](https://github.com/dengmengmian/muxlayer/releases/download/v2.0.22/MuxLayer_2.0.22_aarch64.dmg) |
| macOS Intel | [MuxLayer 2.0.22](https://github.com/dengmengmian/muxlayer/releases/download/v2.0.22/MuxLayer_2.0.22_x64.dmg) |
| Windows 10 / 11 | [MuxLayer 2.0.22](https://github.com/dengmengmian/muxlayer/releases/download/v2.0.22/MuxLayer_2.0.22_x64-setup.exe) |
| Debian / Ubuntu | [MuxLayer 2.0.22](https://github.com/dengmengmian/muxlayer/releases/download/v2.0.22/MuxLayer_2.0.22_amd64.deb) |
| Other Linux distros | [MuxLayer 2.0.22](https://github.com/dengmengmian/muxlayer/releases/download/v2.0.22/MuxLayer_2.0.22_amd64.AppImage) |

On macOS:

```bash
brew install --cask dengmengmian/tap/muxlayer
```

**Windows:** Builds are currently unsigned, so SmartScreen may warn on first install. See the [installation and build notes](./docs/full-reference.md#installation--build).

Existing installations using the legacy `agentgate` cask remain supported and continue receiving the MuxLayer app. New installations should use `muxlayer`.

## Documentation

- [Full reference](./docs/full-reference.md)
- [Codex Desktop with third-party APIs and plugins](./docs/use-codex-desktop-with-third-party-api-and-plugins.md)
- [Codex + DeepSeek](./docs/use-codex-with-deepseek.md)
- [Codex + Xiaomi MiMo](./docs/use-codex-with-mimo.md)
- [Claude Code + DeepSeek](./docs/use-claude-code-with-deepseek.md)
- [Claude Code + GitHub Copilot](./docs/use-claude-code-with-github-copilot.md)
- [Gemini CLI](./docs/use-gemini-cli-with-muxlayer.md)
- [OpenCode](./docs/use-opencode-with-muxlayer.md)
- [Local models](./docs/use-local-models-with-muxlayer.md)

## Open-source toolkit

MuxLayer is part of a small AI developer toolkit:

- [CodeLeveler](https://github.com/dengmengmian/CodeLeveler) — inspect, edit, run, and verify code in the terminal.
- [ReviewGate](https://github.com/dengmengmian/ReviewGate) — review code changes and surface high-confidence issues.

## Development

```bash
pnpm install
pnpm tauri dev
```

```bash
pnpm brand:check
pnpm test:run
pnpm build
```

## Community

- Questions and setup help: [Discussions](https://github.com/dengmengmian/muxlayer/discussions)
- Bugs and provider requests: [Issues](https://github.com/dengmengmian/muxlayer/issues)
- Contributing: [CONTRIBUTING.md](./CONTRIBUTING.md)

## Compatibility

MuxLayer was formerly AgentGate. Existing desktop update identity, data directories, and legacy headless names remain compatible.

## License

MIT
