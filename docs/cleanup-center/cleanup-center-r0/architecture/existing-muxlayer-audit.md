# 现有 MuxLayer 工程架构与基础能力审计（Cleanup Center R0）

- 审计日期：2026-12-28
- 审计对象：`<repo-root>`；审计开始 HEAD `78f88dd`（`发布 v2.0.22：新增网络中心与桌面快捷截图`），审计期间外部进程又提交 `eae23dd`（网站/README）与 `f2d585d`（快捷键录入与事件注册修复，改动 `src-tauri/src/lib.rs` + `src/lib/bindings.ts`），**审计收尾 HEAD `f2d585d`**；工作区 clean（`docs/dev/` 被 `.gitignore:87` 忽略，本文档不进入 git 跟踪）
- 审计方式：只读源码（`rg`/`sed`/`find`/`wc`），未运行 `cargo build/test`、`pnpm` 脚本或任何清理命令，未修改产品代码
- 审计快照异常（如实记录）：
  - 仓库根 **没有** `AGENTS.md` / `CLAUDE.md`（`find` 核对）[SOURCE_VERIFIED 仓库根]
  - 审计开始时工作区非 clean：`README.md`、`README_ZH.md`、`docs/full-reference*.md`、`site/*` 已被外部修改，`src-tauri/src/lib.rs` 在审计期间先被外部修改（`collect_events!` 注册块位置移动，后并入提交 `f2d585d`）；审计结束时 `git status --short --untracked-files=all` 为空 [SOURCE_VERIFIED git status + git log]
  - `docs/dev/cleanup-center-r0/architecture/` 审计前为空；审计期间同目录出现了其他 R0 并行产物（`cleanup-execution.md`、`disk-accounting.md`、`rule-engine.md`、`scanner-design.md`）与 `01-environment-and-baseline.md`、`research/cargo-sweep.md` [SOURCE_VERIFIED]
  - 本文引用 `src-tauri/src/lib.rs` 的行号以**收尾时磁盘版本（HEAD f2d585d）**为准（已复核）
- 证据等级：`[SOURCE_VERIFIED path:line]` 源码实测；`[DOCUMENTED]` 已有文档/注释；`[INFERRED]` 基于源码的推断；`[UNKNOWN]` 无法静态确认
- 措辞约定：「成熟」= 已有多处生产使用与测试；「可用」= 存在且可复用但覆盖有限；「原型」= 存在但仅单点/基础设施薄弱；「不存在」= 无实现

## 0. 结论先行

1. MuxLayer 桌面壳（`src-tauri/package agentgate`，v2.0.22）与公司级 MeshVia workspace **彼此隔离**：`src-tauri` 被根 `Cargo.toml` exclude，拥有独立 `Cargo.lock`、独立 lints（根 workspace 的 `unsafe_code = "forbid"` **不适用于** `src-tauri`）[SOURCE_VERIFIED Cargo.toml:32,94 src-tauri/Cargo.toml:1-3,160-161]。
2. 桌面端已有一个成熟的大型功能域范例（Network Center）：核心在根 workspace crate `crates/muxlayer-network`，Tauri 侧仅 `NetworkManager` + `app/commands/network.rs` 薄封装，前端独立 `src/pages/network/*` + 专用 `networkApi` JSON 字符串通道 [SOURCE_VERIFIED src-tauri/src/app/network.rs:16-24 src-tauri/src/app/commands/network.rs:1-31 src/lib/networkApi.ts:83]。
3. **不存在**的清理中心基础能力：全盘/大目录递归遍历器（无 `walkdir`/`jwalk`/`ignore` 直接依赖）、目录大小统计、系统卷容量/磁盘信息（无 `statvfs`/`sysinfo`/`df`）、文件监听（无 `notify`/FSEvents crate）、通用任务/取消/进度底座、应用卸载、桌面端废纸篓实现、文件选择/目录选择插件（无 `tauri-plugin-dialog`）[SOURCE_VERIFIED 见 §2、§3]。
4. **存在**可复用的关键底座：SQLite 主库（r2d2 + rusqlite，schema v12，23 张表）、`AppError` 错误模型、`fsutil`（家目录解析/原子写/可重入配置锁）、`runtime::{spawn, db_blocking}` + `run_blocking` + `spawn_blocking`、取消令牌（`tokio_util::CancellationToken`，目前仅 network crate 用）、`tauri-specta` 自动生成 bindings、15 个事件类型注册机制、Toast/Dialog/useConfirm/Inspector/Loading/LoadFailed/Blank 等 UI 组件、i18n（中英同表强校验）、theme token 与深浅色机制、剪贴板「preview token → confirm」两阶段清理范式 [SOURCE_VERIFIED 见 §2]。
5. 现有「删除」几乎都是**不可恢复的 `std::fs::remove_file/remove_dir_all`**（会话日志删除、skills 删除等）；唯一废纸篓实现是 workspace 里 `meshvia-desktop::local_fs::trash`（移入 `~/.Trash`，冲突加序号），但**桌面端没有任何调用方** [SOURCE_VERIFIED crates/meshvia-desktop/src/local_fs.rs:122-148；src 无调用]。
6. 数据落盘**分裂在两处**：desktop 主库在 Tauri `app_data_dir`（macOS `~/Library/Application Support/com.mengmian.agentgate/agentgate.db`），而 token、`sessions.db`、各客户端官方配置备份目录、托管 CLI 在 `~/.muxlayer`（`local_token::token_dir()`/`compat::default_cli_data_dir`），`MUXLAYER_DB_PATH` 可覆盖 token 目录 [SOURCE_VERIFIED src-tauri/src/storage/db.rs:43-50 src-tauri/src/security/local_token.rs:19-29 src-tauri/src/compat.rs:7-25]。
7. 清理中心最合理落点是 **`src-tauri/src/cleanup/` 独立模块 + `app/commands/cleanup.rs`**（桌面专属、直接复用 AppState/DB/错误/事件/阻塞池）；若规则引擎需要被 CLI/MeshVia 复用，再把纯核心抽到根 workspace 新 crate（参照 `muxlayer-network`），不建议 R0 引入独立 Helper 进程 [INFERRED §3.1]。

---

## 1. 工程结构与构建基线

### 1.1 仓库顶层与 Cargo workspace

| 项 | 实际值 | 证据 |
| --- | --- | --- |
| 桌面应用栈 | Tauri v2 + React 19 + Vite 7 + Tailwind CSS v4 + zustand 5 + react-router 7 + lucide-react | `[SOURCE_VERIFIED package.json:36-51]` |
| 桌面包 | `src-tauri/Cargo.toml` package `agentgate` v2.0.22，lib `agentgate_lib`，bins：`MuxLayer`（`required-features=["desktop"]`）、`agentgate-serve`（`required-features=["cli"]`） | `[SOURCE_VERIFIED src-tauri/Cargo.toml:2-3,48-59]` |
| 根 workspace | `resolver = "2"`，**25 个 members**：14 个 `crates/meshvia-*`、2 个 `crates/muxlayer-*`（network / native-tun）、6 个 `native/*`（windows-host、macos-utun、utun-helper、exit-harness、dev-host、linux-tun）、3 个 `services/*`（controller/relay/edge） | `[SOURCE_VERIFIED Cargo.toml:3-30]` |
| workspace 排除 | `exclude = ["src-tauri", "apps/client/src-tauri", "fuzz"]`；根目录另有 `apps/client`（未参与桌面构建） | `[SOURCE_VERIFIED Cargo.toml:32]` |
| workspace lints | `unsafe_code = "forbid"`、clippy `todo = "warn"`；`license = "UNLICENSED"`，version 0.1.0，rust-version 1.82 | `[SOURCE_VERIFIED Cargo.toml:36-38,92-96]` |
| `src-tauri` lints | 仅 `unexpected_cfgs` warn（声明 `cfg(mobile)`）；**没有** `unsafe_code = "forbid"`，代码中实际使用 `unsafe`（objc2 `msg_send!` 等） | `[SOURCE_VERIFIED src-tauri/Cargo.toml:160-161 src-tauri/src/clipboard/window/macos.rs:32-47]` |
| 桌面特征 features | `default = ["desktop","clipboard-history","screenshot"]`；`cli` 不链接 tauri/webkit（`agentgate-serve` headless） | `[SOURCE_VERIFIED src-tauri/Cargo.toml:10-46]` |
| 关键 Rust 依赖（src-tauri） | `tauri 2`（features `tray-icon`,`macos-private-api`）、`tauri-specta =2.0.0-rc.21`、`specta =2.0.0-rc.22`、`rusqlite 0.43(bundled)`、`r2d2 0.8`、`r2d2_sqlite 0.38`、`tokio 1(features=full)`、`axum 0.7`、`reqwest 0.12`、`serde`、`chrono`、`uuid`、`zip 9`、`toml_edit 0.22`、`clap 4`、`tracing`；可选：`tauri-plugin-{opener,autostart,updater,process,notification,clipboard-manager,global-shortcut}`、`image`、`arboard`、`hex`；平台：`libc`（unix）、`core-foundation`（macos）、`objc2/objc2-foundation/objc2-app-kit`（macos/ios）、`windows-sys 0.61` | `[SOURCE_VERIFIED src-tauri/Cargo.toml:60-158]` |
| src-tauri 路径依赖 | 只依赖 `muxlayer-network = { path = "../crates/muxlayer-network" }`，**不直接依赖**任何 `meshvia-*` crate | `[SOURCE_VERIFIED src-tauri/Cargo.toml:67]` |
| 依赖缺口（与清理相关） | `agentgate` 的 Cargo.lock 依赖清单里**没有** `walkdir`、`jwalk`、`ignore`、`notify`、`sysinfo`、`trash`、`fs_extra`、`dunce`、`nix`；`walkdir` 仅作为 tauri-codegen/jni 传递依赖出现 | `[SOURCE_VERIFIED src-tauri/Cargo.lock:69-130,7081,7108,3339-3343]` |

#### 1.1.1 数据落盘位置（实测）

| 数据 | 路径 | 证据 |
| --- | --- | --- |
| 主库 | `app_data_dir/agentgate.db`（macOS `~/Library/Application Support/com.mengmian.agentgate/agentgate.db`；identifier 见 tauri.conf）；WAL + 0600，目录 0700（仅新建时）；`MUXLAYER_DATA_DIR_ID` 可在编译期改写 app_data_dir 的 Application Support 子目录名 | `[SOURCE_VERIFIED src-tauri/src/storage/db.rs:43-50,75-104 src-tauri/src/lib.rs:781-800 src-tauri/tauri.conf.json:6]` |
| 剪贴板历史 | `app_data_dir/clipboard/history-v2.sqlite3`（独立 SQLite，schema v2，表 `meta/entries/groups/group_members`）+ `app_data_dir/clipboard/settings.json` | `[SOURCE_VERIFIED src-tauri/src/clipboard/store.rs:18,112-145 src-tauri/src/clipboard/settings_file.rs:7-8 src-tauri/src/lib.rs:804]` |
| 截图设置 | `app_data_dir/screenshot.json` | `[SOURCE_VERIFIED src-tauri/src/lib.rs:829]` |
| Network Center | `app_data_dir/network/`：`profiles.json` + `profiles.backup.json`、`modules.json`、`dns-fake-ip-state.json`、`transparent/`、`system-proxy-watchdog.log`；凭据在 macOS Keychain（service `com.mengmian.agentgate.network`，`MUXLAYER_SECRET_STORE=file` 时回退 0600 文件 `secrets/`），不在 JSON | `[SOURCE_VERIFIED src-tauri/src/lib.rs:870-873 crates/muxlayer-network/src/store.rs:20-22 crates/muxlayer-network/src/service.rs:1057-1075,5781 crates/muxlayer-network/src/secret.rs:14,267-296]` |
| Agent Gateway | 复用 desktop `app_data_dir`：IPC Unix socket（目录 0700、socket 0600，macOS/Linux；Windows pipe）`agent-service.sock`，token，任务库同 `agentgate.db`（服务自己打开同一路径） | `[SOURCE_VERIFIED src-tauri/src/agent_gateway/ipc.rs:7,70-118,166-210 src-tauri/src/app/agent_gateway.rs:1045-1047]` |
| token / 会话缓存 / 官方配置备份 / 托管 CLI | `~/.muxlayer`（`local_token::token_dir()`；`compat::default_cli_data_dir` 新装用 `~/.muxlayer`，旧目录有 `agentgate.db` 或 `token` 时沿用 `~/.agentgate`；`MUXLAYER_DB_PATH` 覆盖 token 目录）：`token`、`sessions.db`（模型会话 L2）、`<client>_official/`（codex/claude_code/gemini_cli/atomcode 的 `saved_dir()`）、`bin/agentgate-serve` | `[SOURCE_VERIFIED src-tauri/src/security/local_token.rs:19-33 src-tauri/src/compat.rs:7-25 src-tauri/src/gateway/session_store.rs:71-73 src-tauri/src/tools/codex.rs:52-54 src-tauri/src/tools/claude_code.rs:45-47 src-tauri/src/tools/gemini_cli.rs:47-49 src-tauri/src/tools/atomcode.rs:36-38 src-tauri/src/app/bundled_cli.rs:30-35]` |
| 客户端官方配置备份（own_backup） | `token_dir/<client>_official/{config.toml,settings.json,auth.json,.env}`（0600），由各 `tools/*` 在 apply 时生成 | `[SOURCE_VERIFIED src-tauri/src/tools/codex.rs:56-61 src-tauri/src/tools/client_files.rs:17-49]` |
| 客户端应用历史 | 主库 `client_apply_history` 表（每 client 1 条 initial 永久 + 最近 10 条） | `[SOURCE_VERIFIED src-tauri/src/storage/apply_history.rs:13-21,173-185]` |

### 1.2 `src-tauri/src` 模块树

体量：`src-tauri/src` **261 个 `.rs`，137,686 行** [SOURCE_VERIFIED wc]；顶层模块声明见 `src-tauri/src/lib.rs:9-42`：

```
src-tauri/src/
├── lib.rs                     # 模块声明、build_specta/collect_commands/collect_events、run() 装配(1594 行)
├── main.rs                    # 入口: proxy watchdog 模式判断 → dispatch_process_owner → run()
├── compat.rs                  # MUXLAYER_/AGENTGATE_ 兼容 env、CLI 数据目录(~/.muxlayer vs ~/.agentgate)
├── fsutil.rs                  # home_dir / atomic_write / read_config_or_empty / lock_client_configs
├── runtime.rs                 # spawn (tauri::async_runtime | tokio) / db_blocking / db_blocking_detached
├── errors/{mod.rs,codes.rs}   # AppError {code,message,detail,suggestion,upstream} + 174 个错误码常量
├── app/                       # 桌面壳层(仅 feature=desktop)
│   ├── mod.rs, state.rs       # AppState { db, gateway_runtime, wake, pet_click_through }
│   ├── events.rs              # 15 个 tauri-specta Event
│   ├── commands/              # 18 个命令模块 + mod.rs（332 个唯一命令）
│   │   ├── network.rs(3319行,63命令) clients.rs(70) clipboard.rs(49) route_profiles.rs(22)
│   │   ├── sessions.rs(22) providers.rs(21) logs.rs(20) agent_gateway.rs(16) pet.rs(16)
│   │   ├── instructions_skills.rs(13) gateway.rs(12) diagnostics.rs(10) pricing.rs(6)
│   │   └── window.rs(4) lines.rs(3) config.rs(2) gateway_manager.rs(2) mod.rs
│   ├── network.rs             # NetworkManager (Mutex<Option<Arc<NetworkService>>> + 生命周期锁 + deeplink)
│   ├── agent_gateway.rs       # Agent Gateway 桌面管理: CLI/agent 探测、service 启停、MCP 写入、任务查询
│   ├── gateway_manager.rs     # Model Gateway(进程内) + Agent Gateway(独立进程) 启动编排
│   ├── tray.rs, quit.rs, pet_gate.rs, cc_notify.rs, bundled_cli.rs, dev_tun.rs, transparent_host.rs
├── gateway/                   # Model Gateway: axum 路由、SSE、协议转换、failover、budget、metrics
├── protocol/, providers/, transform/, models/
├── storage/                   # SQLite(r2d2) + migrations + 各仓储模块 + request_logs/ 子模块
├── session_host/              # Claude Code/Codex/CodeLeveler 只读发现与索引（9 个源文件 + tests）
├── session_sync/              # Claude/Codex/Gemini 会话日志 → request_logs 同步（含 delete_session_file）
├── agent_gateway/             # Agent Service: protocol/service/store/ipc/mcp(stdio server)/claude/codex/process
├── tools/                     # 9 客户端配置、MCP 客户端配置、skills、instructions、process_detect…
├── diagnostics/               # checks/report/health_probe/cost_alert/speedtest/test_failure
├── security/                  # local_token / cli_exposure / redaction / repro_export
├── clipboard/                 # 剪贴板历史(独立 SQLite + 轮询 + 多窗口 + cleanup)
├── screenshot/                # 截屏(macOS/Windows/Linux 平台文件 + runtime + tests)
├── shortcuts/                 # 全局快捷键(冲突检测/录制/macOS/Windows/Snipaste)
└── wake/                      # 防休眠(caffeinate) WakeManager
```

- 命令统计：`#[tauri::command]` 属性出现 **358 次**（含 `cfg` 互斥的 feature stub 重复定义，如 clipboard 模块 49 次里有 20+ 个是 `#[cfg(not(feature))]` 占位），**唯一命令函数名 332 个，全部登记在 `collect_commands!`** [SOURCE_VERIFIED `python3` 对 `src-tauri/src` + `src-tauri/src/lib.rs:158` 统计]
- 顶层 `#[cfg(feature = "desktop")]` 门控的模块：`app`、`clipboard`、`screenshot`、`shortcuts`、`tools`、`diagnostics::{checks,cost_alert,health_probe,report}` [SOURCE_VERIFIED src-tauri/src/lib.rs:10-35 src-tauri/src/diagnostics/mod.rs:4-12]
- `lib.rs` 关键装配：`build_specta()`（events 140 行、commands 158 行）→ `export_ts_bindings` (530) → `run()` (632) → `.plugin(tauri_plugin_notification::init())` (769) → `.setup` (770)：`mount_events` (773)、`forward_gateway_activity` (774)、`AppState` manage (863)、`NetworkManager::open(app_data_dir.join("network"))` (871)、`local_token::ensure_token` (908)、日志保留清理循环 (910-965)、`session_sync::periodic::spawn` (966)、`session_host::spawn` (969)、`health_probe::spawn` (975)、`cost_alert::spawn` (980)、托盘、`bundled_cli::ensure_for_startup` + `gateway_manager::start_enabled` (993-1008)、创建 pet 窗口 → `.invoke_handler(invoke_handler)` (1124) [SOURCE_VERIFIED src-tauri/src/lib.rs 行号]

### 1.3 前端目录、路由与页面

- 体量：`src/` 377 个文件；`.ts/.tsx/.css` 合计 **86,962 行**；68 个 vitest 测试文件 [SOURCE_VERIFIED wc/find]
- 目录：`src/app`（App/routes）、`src/components/{ui,layout,common}`、`src/pages/{,network,requests,sessions,providers,lines,extensions,agents,settings}`、`src/store`（zustand）、`src/lib`（api/bindings/i18n/theme/networkApi/files/hooks）、`src/clipboard`（第二入口，`clipboard.html`）、`src/pet`（桌宠窗口）、`src/types`、`src/data` [SOURCE_VERIFIED find src]

| 路由 | 页面/入口 | 说明 | 证据 |
| --- | --- | --- | --- |
| `/` | `LinesPage`（同步加载） | 线路总览 | `[SOURCE_VERIFIED src/app/App.tsx:112]` |
| `/setup` | `SetupPage`（lazy） | 首次配置向导 | `[SOURCE_VERIFIED src/app/App.tsx]` |
| `/providers`, `/providers/:id` | `Providers` | 供应商（重定向到 `?id=`） | `[SOURCE_VERIFIED src/app/App.tsx]` |
| `/clients` | `ClientsPage` | 客户端接入 | `[SOURCE_VERIFIED src/app/App.tsx:113]` |
| `/usage` | `UsagePage` | 用量/费用 | `[SOURCE_VERIFIED src/app/App.tsx]` |
| `/gateway` | `GatewayPage` | 模型网关配置/状态 | `[SOURCE_VERIFIED src/app/App.tsx]` |
| `/diagnostics` | `DiagnosticsPage` | 自检/诊断包 | `[SOURCE_VERIFIED src/app/App.tsx]` |
| `/requests` | `Requests`（含 `?view=usage`） | 请求日志/会话用量 | `[SOURCE_VERIFIED src/app/App.tsx:120]` |
| `/sessions` | `Sessions` | Session Host（Claude/Codex/CodeLeveler 会话） | `[SOURCE_VERIFIED src/app/App.tsx:121]` |
| `/agents` | `AgentGateway` | Agent 互调（外部 Agent/客户端/任务） | `[SOURCE_VERIFIED src/app/App.tsx:122]` |
| `/service` | `agents/ServicePage` | Agent 服务详情 | `[SOURCE_VERIFIED src/app/App.tsx]` |
| `/extensions` → `/extensions/:section` | `Extensions`（`mcp`/`skills`/`instructions`） | 扩展管理 | `[SOURCE_VERIFIED src/app/App.tsx src/app/routes.ts:49]` |
| `/network` → `/network/:section` | `NetworkCenter`（proxy/connections/processes/apps/ai/rules/dns/http/mitm/…） | 网络中心 | `[SOURCE_VERIFIED src/app/App.tsx:133 src/pages/network/NetworkCenter.tsx:36-48]` |
| `/settings` → `/settings/:section/*` | `SettingsHome`（general/rules/security/data/pet/chat/clipboard/screenshot/about） | 设置 | `[SOURCE_VERIFIED src/app/App.tsx:143 src/app/routes.ts:50-60 src/pages/SettingsHome.tsx]` |
| `/settings/*` 旧地址 | `LEGACY_ROUTES` 重定向表 | 兼容书签/深链 | `[SOURCE_VERIFIED src/app/routes.ts:62-72]` |
| 独立窗口入口 | `src/main.tsx` 按 `getCurrentWindow().label` 分流：`pet` → `PetApp`、`clipboard-settings` → `ClipboardSettingsApp`、其余 `App` | 多 webview 共用一个 bundle | `[SOURCE_VERIFIED src/main.tsx:14-45]` |

导航条目：`PRIMARY_NAV` 7 项（`/`、`/providers`、`/requests`、`/sessions`、`/agents`、`/extensions`、`/network/proxy`）+ `CLIENTS_NAV`（`/clients`）+ `USAGE_NAV`（`/usage`）+ `ENGINE_NAV`（`/gateway`、`/service`）+ `SETTING_SECTIONS` [SOURCE_VERIFIED src/app/routes.ts:22-60]。

### 1.4 IPC 机制与错误模型

- **机制**：`tauri-specta 2.0.0-rc.21` + `specta 2.0.0-rc.22`。每个命令 `#[tauri::command] + #[specta::specta]`，返回 `Result<T, AppError>`；`build_specta()` 一份清单同时驱动 TS 生成与 `invoke_handler`；debug 构建与 `specta_export_tests` 在 `cargo test` 时把 `src/lib/bindings.ts`（4,741 行）写到前端；CI 检查 bindings 不漂移 [SOURCE_VERIFIED src-tauri/src/lib.rs:130-158,530-560; .github/workflows/ci.yml:215-222]
- **事件**：`app/events.rs` 定义 15 个 `tauri_specta::Event` 结构体（`GatewayActivityChanged`、`PetBubble`、`PetGatewayStateChanged`、`PetSettingsChanged`、`PetClickThroughChanged`、`PetMemoryReset`、`PetChatUpdated`、`PetMemoryChanged`、`PetOpenSettings`、`PetOpenGateway`、`PetOpenLogs`、`QuitRequested`、`ClipboardHistoryChanged`、`ClipboardStateChanged`、`ClipboardPreferencesChanged`），`collect_events!` 注册；前端 `events.xxx.listen()`；另有原始事件 `app.emit("network://deeplink", raw)` [SOURCE_VERIFIED src-tauri/src/app/events.rs:19-110 src-tauri/src/lib.rs:140-156,1139 src/lib/bindings.ts:3039-3070]
- **事件节流范例**：`forward_gateway_activity` 用 watch channel + 200ms 合并推送（`lib.rs:616-628`）[SOURCE_VERIFIED]
- **错误模型**：`AppError { code: String, message: String, detail: Option<String>, suggestion: Option<String>, #[serde(skip)] upstream }`（注意 `upstream` 不序列化给前端）；构造：`not_found`（`NOT_FOUND`）、`validation`（`VALIDATION_ERROR`）、`database`（`DATABASE_ERROR`）、`internal`（`INTERNAL_ERROR`）、`From<rusqlite::Error>`、`From<reqwest::Error>`（`NETWORK_ERROR`）；`errors/codes.rs` 集中 174 个 `pub const` 字符串常量（前端契约，硬编码字符串）[SOURCE_VERIFIED src-tauri/src/errors/mod.rs:7-90 src-tauri/src/errors/codes.rs:1-174]
- **前端封装**：`src/lib/api.ts` 对 `Result<T, AppError>` 做 `unwrap`（ok→data，error→throw `{code,message,detail,suggestion}` 归一化）；`src/lib/networkApi.ts` 另行提供 JSON 字符串通道（Rust 侧 `serde_json::to_string`，前端 `parse`），因为 network 模型不逐字段生成 specta 类型 [SOURCE_VERIFIED src/lib/api.ts:28-47 src/lib/networkApi.ts:1-80]
- **`Channel<T>`**：目前仅 `shortcuts::shortcut_record(on_shortcut: tauri::ipc::Channel<String>)` 用于快捷键录制流式回调，**没有**通用的任务进度 Channel [SOURCE_VERIFIED src-tauri/src/shortcuts/mod.rs:57-66]

### 1.5 构建、打包、能力配置

| 项 | 实际 | 证据 |
| --- | --- | --- |
| Tauri 配置 | `productName=MuxLayer`、`identifier=com.mengmian.agentgate`、窗口 1280×800 / 最小 960×600、`macOSPrivateApi=true`；CSP `default-src 'self' ... style-src 'self' 'unsafe-inline' img-src 'self' data: blob: asset: http://asset.localhost https: connect-src 'self' ipc: http://ipc.localhost` | `[SOURCE_VERIFIED src-tauri/tauri.conf.json:3-25]` |
| 打包目标 | `dmg, nsis, msi, appimage, deb`；`externalBin: ["binaries/agentgate-serve"]`；`createUpdaterArtifacts=true`；updater 指向 GitHub releases `latest.json` | `[SOURCE_VERIFIED src-tauri/tauri.conf.json:28-50]` |
| 现有 externalBin 实体 | 仅 `src-tauri/binaries/agentgate-serve-aarch64-apple-darwin`（12.4 MB） | `[SOURCE_VERIFIED src-tauri/binaries/]` |
| Capabilities（4 个） | `default.json`（窗口 `main`）：`core:default`、`opener:default`、`updater:default`、`process:default`、`clipboard-manager:allow-read-text/write-text`、`autostart:allow-enable/disable/is-enabled`；`pet.json`（拖动/定位/穿透等窗口权限）；`clipboard.json`（面板 show/hide/close/focus）；`clipboard-settings.json`（show/set-focus）。**无** `notification:*`、**无** `dialog:*`、**无** fs 权限 | `[SOURCE_VERIFIED src-tauri/capabilities/default.json src-tauri/capabilities/{pet,clipboard,clipboard-settings}.json]` |
| `Info.plist` | 仅 `CFBundleURLTypes`（scheme `muxlayer`，用于 `muxlayer://install-config` 深链）；**无任何 `NS*UsageDescription`** | `[SOURCE_VERIFIED src-tauri/Info.plist:1-15]` |
| build.rs | macOS：编译 `native/process_owner.c`、`native/transparent_host.m`（-fobjc-arc），链接 `NetworkExtension/SystemExtensions/Security/Foundation`；clipboard/screenshot 时链接 `QuartzCore/Carbon` 并编译 `shortcuts/shortcut.m`；screenshot 链接 `ScreenCaptureKit`(weak)、`CoreGraphics`、`screenshot/macos.m`；clipboard 编译 `clipboard/window/launch.m`；Linux screenshot 用 pkg-config GTK3 编译 `portal.c`；仅 `desktop` feature 下执行 `tauri_build::build()` | `[SOURCE_VERIFIED src-tauri/build.rs:1-74]` |
| 签名/公证 | `release-macos.sh` 对 `agentgate-serve` 单独 `codesign --options runtime`，随后构建透明代理扩展、notarize/staple；`build-macos-candidate.sh` 对嵌套二进制/主应用 `--options runtime`，嵌入 TUN 扩展时给主应用套 `packaging/macos/tun/MuxLayer-NetworkExtensions.entitlements.template`（仅 `com.apple.developer.networking.networkextension` + `system-extension.install`）；普通构建**主应用无 entitlements 文件** | `[SOURCE_VERIFIED scripts/release-macos.sh:60-110 scripts/build-macos-candidate.sh:320-345 packaging/macos/tun/MuxLayer-NetworkExtensions.entitlements.template]` |
| 前端构建 | Vite 7 + `@tailwindcss/vite`；`define` 注入 `__SCREENSHOT_ENABLED__`/`__CLIPBOARD_HISTORY_ENABLED__`（由 `VITE_SCREENSHOT`/`VITE_CLIPBOARD_HISTORY` 控制）；多入口 `index.html` + `clipboard.html`（依赖关闭时只打 index）；端口 1420 | `[SOURCE_VERIFIED vite.config.ts:1-40 vitest.config.ts]` |

### 1.6 测试体系

| 类别 | 实际 | 证据 |
| --- | --- | --- |
| 前端单测 | vitest 4（jsdom、globals、setup `@testing-library/jest-dom`），`include: src/**/*.test.{ts,tsx}`，68 个测试文件 | `[SOURCE_VERIFIED vitest.config.ts vitest.setup.ts; find src]` |
| UI CSS 约束 | `scripts/test-ui-css.mjs`：校验浅/深两套 palette 键一致、正文对比度 ≥4.5、`focus-visible` 2px、`prefers-reduced-motion`、字号下限等；`pnpm test:run = vitest run && pnpm test:ui-css` | `[SOURCE_VERIFIED scripts/test-ui-css.mjs:1-95 package.json:23-24]` |
| Playwright 冒烟 | `pnpm test:playwright` → `pnpm build && node scripts/test-playwright-smoke.mjs` | `[SOURCE_VERIFIED package.json:26]` |
| Rust 单测（src-tauri） | `src-tauri/src` 内 `#[test]` 2,073 个 + `#[tokio::test]` 142 个；`#[cfg(test)]` 模块 383 处；`cargo test --manifest-path src-tauri/Cargo.toml --lib`（CI 先跑 `--no-default-features --features cli --lib`） | `[SOURCE_VERIFIED rg 统计; .github/workflows/ci.yml:159,215 scripts/test-ci-local.sh:21-25]` |
| Rust 集成测试 | `src-tauri/tests/` 13 个测试文件 + `common/`：`agent_gateway_codex_live`、`agent_gateway_mcp_ipc`、`agent_gateway_phase_three_cli`、`agent_gateway_phase_two_live`、`capability_fixture`、`copilot_upstream`、`deepseek_capabilities`、`kimi_capabilities`、`mimo_capabilities`、`protocol_fixture`、`real_clients`、`request_lifecycle`、`smoke_test` | `[SOURCE_VERIFIED find src-tauri/tests]` |
| workspace crates 测试 | `crates/` 内 `#[test]` 701 + `#[tokio::test]` 411（含 network/native-tun/meshvia） | `[SOURCE_VERIFIED rg 统计]` |
| 脚本测试 | `scripts/test-ci-local.sh`、`test-quickstart-core.sh`、`test-release-local.sh`、`test-gateway-*.sh`、`test-macos-*.sh`、`test-responses-*.sh`、`test-chat-completions-*.sh`、`test-integration.sh`、`test-ui-css.mjs`、`test-playwright-smoke.mjs`、`test_*.py`（network transaction / tun helper / r9 perf） | `[SOURCE_VERIFIED ls scripts/test-*]` |
| bindings 防漂移 | CI 在 `cargo test --lib` 后检测 `src/lib/bindings.ts` 是否有 diff；`specta_export_tests::full_export_covers_all_domains` 断言代表性类型/命令存在 | `[SOURCE_VERIFIED .github/workflows/ci.yml:215-222 src-tauri/src/lib.rs:546-612]` |

### 1.7 平台适配与 MeshVia 迁入模块

- `src-tauri` 平台分支（`cfg` 实测计数）：`target_os="macos"` 出现于 clipboard/window.rs(14)、agent_gateway/process.rs(13)、app/agent_gateway.rs、lib.rs、transparent_host.rs、shortcuts/runtime.rs(6)、app/commands/clipboard.rs、cc_notify.rs 等；`unix`/`windows` 分支在 agent_gateway/{codex,ipc,process}、process_detect、bundled_cli、fsutil、db.rs、wake/backend.rs、notification fallback 等 [SOURCE_VERIFIED rg cfg 统计]
- 平台文件组织范例（未来清理中心可照抄）：`clipboard/platform/{macos.rs,windows.rs,stub.rs}`（`cfg(target_os)` + 非 mac/win 走 stub）、`screenshot/{macos.rs,windows.rs,linux.rs,runtime.rs}`、`shortcuts/{macos.rs,windows.rs,runtime.rs}` [SOURCE_VERIFIED src-tauri/src/clipboard/platform/mod.rs:5-17 src-tauri/src/screenshot/runtime.rs:6-12]
- MeshVia 迁入模块与桌面关系：
  - `src-tauri` 只直接依赖 `muxlayer-network`；`muxlayer-network` 依赖 `meshvia-connect`、`meshvia-desktop`、`meshvia-gateway`、`meshvia-types`、`muxlayer-native-tun` [SOURCE_VERIFIED crates/muxlayer-network/Cargo.toml:10-37 src-tauri/Cargo.toml:67]
  - `meshvia-desktop` 被 `muxlayer-network` 实际使用的只有 `SystemProxyManager/SystemProxy*`、`Module*View` 和 `process_start_identity`/`same_process_alive`（`service.rs:13,921,952,4296-4298`）；其 `local_fs`（含 `trash`）和 `processes` 虽在 `lib.rs` re-export，但 **`muxlayer-network` 与 `src-tauri` 都未调用**（network 自带 `processes.rs`）[SOURCE_VERIFIED crates/muxlayer-network/src/service.rs:13-16,921,952 crates/meshvia-desktop/src/lib.rs:17-52]
  - `crates/muxlayer-native-tun`：Darwin utun 后端 + 特权 helper 协议 + 事务性系统网络控制；macOS 实现位于 `cfg(target_os="macos")` 模块（`mac`, `dns`）[SOURCE_VERIFIED crates/muxlayer-native-tun/src/lib.rs:1-34]
  - macOS helpers：`native/macos/{meshvia-utun-helper,meshvia-macos-utun,meshvia-dev-host,meshvia-macos-exit-harness}` + Swift 扩展 `native/macos/{transparent-extension,packet-tunnel-extension}`；Windows `native/windows/meshvia-windows-host` + `install-service.ps1`；Linux `native/linux/meshvia-linux-tun` [SOURCE_VERIFIED ls native/*]
  - `apps/client`（前端+`src-tauri`）在根 workspace 排除列表内，本次未纳入桌面构建 [SOURCE_VERIFIED Cargo.toml:32]

---

## 2. 已有基础能力逐项查证

### 2.1 文件系统访问与遍历

| 项 | 结论 | 证据 |
| --- | --- | --- |
| 基础工具库 | `fsutil`：`home_dir()`（HOME→USERPROFILE，缺失报 `HOME_DIR_UNAVAILABLE`，绝不回落 cwd）、`read_config_or_empty`、`atomic_write`（同目录 tmp→fsync→rename→fsync 父目录，保留权限/软链目标/拒绝只读覆盖/拒绝相对路径）、`lock_client_configs`（进程内全局可重入互斥） | `[SOURCE_VERIFIED src-tauri/src/fsutil.rs:24-250]` |
| 递归遍历 | **无通用遍历器**。全部是手写 `std::fs::read_dir` 循环：session_host（claude/codex/leveler）、session_sync、skills、shortcuts/windows、apps 扫描 | `[SOURCE_VERIFIED rg 'read_dir\(' src-tauri/src]` |
| 递归深度保护 | codex `walk(dir, depth)` 深度上限 6；其余单层/两层 | `[SOURCE_VERIFIED src-tauri/src/session_host/codex.rs:55-80]` |
| 符号链接处理 | 仅点状：`atomic_write` 解析并在目标写入；`snipaste.rs` 用 `symlink_metadata`；无遍历级 symlink 策略/环检测 | `[SOURCE_VERIFIED src-tauri/src/fsutil.rs:159-195 src-tauri/src/shortcuts/snipaste.rs:66-70]` |
| 第三方遍历库 | 无 `walkdir`/`jwalk`/`ignore` 直接依赖（src-tauri Cargo.lock 中 walkdir 仅 tauri-codegen/jni 传递） | `[SOURCE_VERIFIED src-tauri/Cargo.lock:69-130]` |
| 大目录/全盘扫描 | **不存在** | `[SOURCE_VERIFIED rg]` |

### 2.2 文件大小、搜索、索引、路径规范化、用户目录

| 项 | 结论 | 证据 |
| --- | --- | --- |
| 文件大小 | 仅单文件 `metadata().len()`：session jsonl 增量读取（`jsonl.rs`）、codex/claude 文件事实（`meta.rs`/`codeleveler.rs`）、剪贴板历史 DB 文件大小（`disk_bytes`）。**无目录递归汇总大小** | `[SOURCE_VERIFIED src-tauri/src/session_host/jsonl.rs:27,151 src-tauri/src/session_host/meta.rs:10 src-tauri/src/clipboard/store.rs:1139]` |
| 文件搜索 | 无通用文件名/内容搜索引擎；会话索引 `session_host_sessions` 只做 SQL `LIKE` 标题/摘要筛选（`query.rs:35-120`）；request_logs 自有过滤查询 | `[SOURCE_VERIFIED src-tauri/src/session_host/query.rs:35-120]` |
| 索引 | 仅领域索引：session_host 的 7 张表（sessions/messages/sources/scan/conflicts/device/operations）+ session_log_matches；无文件系统索引 | `[SOURCE_VERIFIED src-tauri/src/storage/migrations.rs:120-240,310]` |
| 路径规范化 | `canonicalize` 用于：session_host `meta::canonical`、codeleveler、leveler_discover、agent_gateway（cwd 校验/沙箱）、apps bundle 路径；`fsutil` 仅处理软链 | `[SOURCE_VERIFIED src-tauri/src/session_host/meta.rs:44 src-tauri/src/session_host/codeleveler.rs:472 src-tauri/src/session_host/leveler_discover.rs:77-82 src-tauri/src/agent_gateway/service.rs:316 src-tauri/src/agent_gateway/claude.rs:406-437]` |
| 用户目录发现 | `fsutil::home_dir()`；`Tauri app.path()` 取 `app_data_dir`（lib.rs:781）/`download_dir`（window.rs:43-46）；会话根支持 env 覆盖：`LEVELER_HOME`、`CLAUDE_CONFIG_DIR`、`CODEX_HOME` | `[SOURCE_VERIFIED src-tauri/src/fsutil.rs:24-34 src-tauri/src/session_host/scan.rs:30-46 src-tauri/src/app/commands/window.rs:41-48]` |

### 2.3 系统磁盘 / 卷信息

- **不存在**。`src-tauri/src`、`crates/muxlayer-network/src`、`crates/meshvia-desktop/src` 无 `statvfs`/`statfs`/`sysinfo`/`df`/磁盘容量调用；`network_inventory.rs` 只做网络接口/路由/系统代理清单（meshvia-gateway snapshot），与磁盘无关 [SOURCE_VERIFIED rg 'statvfs|statfs|sysinfo|diskutil|df '; crates/muxlayer-network/src/network_inventory.rs:1-30]

### 2.4 进程列表与检测

| 实现 | 范围/能力 | 成熟度 | 证据 |
| --- | --- | --- | --- |
| `tools/process_detect.rs` | 检测客户端 CLI 进程：Unix `ps -A -ww -o pid= -o args=`，精确 basename（含 node/bun/deno/python 解释器、npm 脚本路径、排除 `.app/Contents/`、过滤自身）；Windows `tasklist /FO CSV /NH`；`kill_client_process` 用 `kill`/`taskkill`、Windows `taskkill` 带 `CREATE_NO_WINDOW` | 成熟（客户端接入专用） | `[SOURCE_VERIFIED src-tauri/src/tools/process_detect.rs:1-100,300-345]` |
| `crates/muxlayer-network/src/processes.rs` | 全量进程清单：`/bin/ps -axo pid=,ppid=,uid=,user=,stat=,%cpu=,rss=,etime=,lstart=,args=` + 二次 `/bin/ps pid=,comm=`；MAX_PROCESSES=8192；保护名单（launchd/WindowServer/…）；`killable`；终止用 `/bin/kill` 前做「pid+启动时间+可执行路径」全身份二次校验；`ProcessView` 不暴露原始命令行只暴露 `command_redacted` | 成熟（Network Center 在用） | `[SOURCE_VERIFIED crates/muxlayer-network/src/processes.rs:1-140,441-600]` |
| `crates/meshvia-desktop/src/processes.rs` | 简单 `ps` 解析（uid/self 过滤、MAX_PROCESSES）、`list_processes`/`kill_process`；仅 meshvia-desktop service 内部使用，未被 src-tauri 调用 | 可用（未接入桌面） | `[SOURCE_VERIFIED crates/meshvia-desktop/src/processes.rs:1-230]` |
| 系统观察 | `observer.rs` 用 `netstat -anv -p tcp|udp` 找连接（pid 归属）、`nettop -P -L 1 -n -x` 累计流量、`ps` 进程清单；2s 采样（`service.rs:88,1266-1280`） | 成熟（仅 macOS） | `[SOURCE_VERIFIED crates/muxlayer-network/src/observer.rs:1-30 crates/muxlayer-network/src/service.rs:88,1224-1280]` |

### 2.5 应用发现 / 应用状态

- 安装应用清单：`muxlayer_network::apps::list_installed_apps()` 扫描 `/Applications`、`/System/Applications`、`/System/Applications/Utilities`、`~/Applications` 的 `.app`，读 `Info.plist`（`CFBundleIdentifier`/`CFBundleExecutable`/`CFBundleIconFile`）；`app_icon_data_uri` 用 `/usr/bin/sips -s format png -Z 64` 转 64px PNG 并 base64（结果上限 512 KB）；应用身份四类 `bundle:/path:/name:/launch:`；`resolve_process_identity` 由可执行路径反推最外层 `.app`（排除嵌套 helper）。仅 macOS 语义 [SOURCE_VERIFIED crates/muxlayer-network/src/apps.rs:1-120,198-220,288-470]
- 应用状态：仅「运行中进程 → 身份」映射 + Network Center 的 per-app 策略连接统计；**无**应用版本/大小/最后使用时间/卸载/关联文件；无 LaunchServices 数据库查询（除 `open`/`osascript` 间接调用）[SOURCE_VERIFIED 同上 + rg]
- 命令入口：`network_installed_apps`、`network_app_icon`、`network_apps_view` [SOURCE_VERIFIED src-tauri/src/app/commands/network.rs:2183-2210]

### 2.6 Git 操作 / Worktree 管理 / 项目管理

| 项 | 结论 | 证据 |
| --- | --- | --- |
| Git 库/命令 | **无**。全仓仅在 `agent_gateway/codex.rs` 的测试里 `Command::new("git")`；无 git2、无 worktree 管理、无提交/分支操作 | `[SOURCE_VERIFIED src-tauri/src/agent_gateway/codex.rs:952 rg '"git"']` |
| 项目管理 | 无独立「项目注册表/项目扫描」。`project` 来自会话记录：`session_host_sessions.project`（Claude 是 projects 目录名、Codex 是 cwd/项目 slug、CodeLeveler 是 project 字段）；`session_projects` 命令做 `SELECT DISTINCT project ... LIMIT 200` | `[SOURCE_VERIFIED src-tauri/src/session_host/query.rs:149-163 src-tauri/src/session_host/claude.rs:60-90]` |
| CodeLeveler 发现 | `leveler_discover::probe` 扫 `~/.leveler/run/sockets/*.sock` + `session-host-leveler-sockets.json` 自定义项；用路径 SHA256 前 8 字节匹配 workspace hash；协议级 `RuntimeInfo` 判断 online/active_turns；不读 git | `[SOURCE_VERIFIED src-tauri/src/session_host/leveler_discover.rs:1-140]` |

### 2.7 Agent session 管理与活动状态

| 子系统 | 能力 | 成熟度 | 证据 |
| --- | --- | --- | --- |
| `session_host`（只读索引） | 发现 Claude Code (`~/.claude/projects/<proj>/*.jsonl`)、Codex (`~/.codex/sessions/**/rollout-*.jsonl` 深度≤6)、CodeLeveler (`~/.leveler`)；扫描写 `session_host_sessions/messages/sources/conflicts/scan/device`；`periodic::spawn` 启动延迟 3s、每 30s 重新扫描；`SCAN_LOCK` try_lock 防重叠；`list_page` 游标分页（默认 50，上限 100），`read_page`（默认 30，上限 50）；`projects`；正文始终留在原生文件，索引可在文件缺失/冲突时标记 missing | 成熟（大量测试，1,885 行 tests.rs） | `[SOURCE_VERIFIED src-tauri/src/session_host/scan.rs:12,26-120 src-tauri/src/session_host/periodic.rs:4-7 src-tauri/src/session_host/query.rs:35-163 src-tauri/src/session_host/registry.rs:100,343]` |
| 活动/等待状态 | `SessionAttention {agent, native_session_id, namespace, reasons}`，`AttentionReason::{Approval, Clarification, OutcomeUnknown}`；`attention()` 来自 CodeLeveler 控制层内存态；前端侧栏角标 `session_attention` store 轮询 `session_list(limit:1).attention_total`；Claude/Codex 仅历史只读，**没有**活跃/等待判断（靠 CC Notify hook 另行通知） | 可用（覆盖 CodeLeveler） | `[SOURCE_VERIFIED src-tauri/src/session_host/model.rs:66-82 src-tauri/src/session_host/leveler_control.rs:975-1000 src-tauri/src/session_host/query.rs:110-118 src/store/sessionAttention.ts:1-30]` |
| `session_sync` | 从 Claude/Codex/Gemini 本地日志增量扫 token 用量写 `request_logs`（`source='*_session'`）；启动 5s 后 + 每小时；`delete_session_file` 用 `fs::remove_file` 删除本地 jsonl（不可恢复），`delete_session` 同时删 request_logs 行 | 成熟 | `[SOURCE_VERIFIED src-tauri/src/session_sync/periodic.rs:21-22,57-90 src-tauri/src/session_sync/claude.rs:300-312 src-tauri/src/session_sync/codex.rs:204-216 src-tauri/src/app/commands/logs.rs:76-91]` |
| `agent_gateway`（Agent Service） | 独立进程 `agentgate-serve agent-service`，Unix socket IPC（macOS/Linux 0700/0600；Windows pipe）单实例锁 + token；任务/会话持久化 `agent_tasks`/`agent_sessions`（SQLite 唯一真相源，写穿缓存）；任务状态 queued/running/completed/failed/cancelled/interrupted；`cancel()` 仅设 `cancel_requested`，由 adapter 终态裁决；重启把未终态任务标 interrupted 并等待对账；`process.rs` + `native/process_owner.c`（macOS libproc `proc_pidinfo` 内核身份 + audit token 防 PID 复用）；桌面 `app/agent_gateway.rs` 管理 CLI 探测、service 启停、MCP 配置写入、任务查询 | 成熟（~11k 行含测试） | `[SOURCE_VERIFIED src-tauri/src/agent_gateway/mod.rs:1-15 src-tauri/src/agent_gateway/service.rs:1-60,94-110,477-510 src-tauri/src/agent_gateway/ipc.rs:7,525-700 src-tauri/src/app/gateway_manager.rs:1-10]` |
| Claude Code 状态 hook | `app/cc_notify.rs` 监听 CC Notification hook 邮箱文件，按事件映射状态 → 桌宠气泡 + 系统通知；hook 写入由 `tools/claude_code::set_cc_hook` 管理 | 可用 | `[SOURCE_VERIFIED src-tauri/src/app/cc_notify.rs:18-170]` |

### 2.8 后台任务、取消、并发、进度事件

| 项 | 现状 | 证据 |
| --- | --- | --- |
| 异步任务入口 | `runtime::spawn`（desktop 走 `tauri::async_runtime::spawn`，cli 走 `tokio::spawn`）；`runtime::db_blocking`（`tokio::task::spawn_blocking` 借 DB 连接）；`db_blocking_detached`（fire-and-forget + warn 日志）；命令层 `commands::run_blocking`（`tauri::async_runtime::spawn_blocking` + `AppError::internal` 包装） | `[SOURCE_VERIFIED src-tauri/src/runtime.rs:1-65 src-tauri/src/app/commands/mod.rs:41-50]` |
| 启动即跑的常驻后台循环 | 日志保留清理（1h）；wake tick（1s）；session_sync（启动 5s + 1h）；session_host 扫描（3s + 30s）；health_probe（30s + 600s）；cost_alert（60s + 1800s）；gateway_manager 自动启动（500ms 后）；NetworkService `start_background`：observer 2s、probe 2s、quota 1s、subscription 60s、TUN reconcile 15s + 系统网络事件（`tokio::sync::mpsc` + debounce）；muxlayer-network 后台任务用 `CancellationToken` + `tokio::select!` | `[SOURCE_VERIFIED src-tauri/src/lib.rs:910-1008 src-tauri/src/session_sync/periodic.rs:21-22 src-tauri/src/diagnostics/health_probe.rs:9-16 src-tauri/src/diagnostics/cost_alert.rs:16-49 crates/muxlayer-network/src/service.rs:88-90,1224-1400]` |
| 取消机制 | 有 `tokio_util::sync::CancellationToken`（仅 `crates/muxlayer-network`：service/native_tun/dns/transparent）；`app/dev_tun.rs` 用 `oneshot::Sender<()>` + `JoinHandle::abort()`；`clipboard/window.rs` 静态 `JoinHandle` abort；`outline.rs` `task.abort()`；**没有**通用 job 注册表/任务句柄/取消 API；AgentService 取消是逻辑标志（见 2.7） | `[SOURCE_VERIFIED crates/muxlayer-network/src/native_tun.rs:19-20,46-47 crates/muxlayer-network/src/service.rs:40,401-402 src-tauri/src/app/dev_tun.rs:31-38,203 src-tauri/src/clipboard/window.rs:14-45]` |
| 并发限制 | 无全局池/信号量；DB r2d2 池 `POOL_MAX_SIZE=8`；`session_host::scan` 用 `static SCAN_LOCK: Mutex<()>` + `try_lock` 保证单飞（忙时返回 `running` 报告）；agent_gateway 状态用 `Mutex<State>` | `[SOURCE_VERIFIED src-tauri/src/storage/db.rs:19 src-tauri/src/session_host/scan.rs:12,53-65 src-tauri/src/agent_gateway/service.rs:14-30]` |
| 进度事件 | **无**通用进度/阶段事件；已有事件只带状态/版本号（`GatewayActivityChanged(u32)` 200ms 合并）；`tauri::ipc::Channel` 仅快捷键录制一处 | `[SOURCE_VERIFIED src-tauri/src/app/events.rs:19-110 src-tauri/src/lib.rs:616-628 src-tauri/src/shortcuts/mod.rs:57-66]` |
| 任务持久化 | 无通用 tasks/jobs 表；仅 Agent Gateway 的 `agent_tasks` 与 `session_host_operations` 台账 | `[SOURCE_VERIFIED src-tauri/src/storage/migrations.rs:120-135,240; src-tauri/src/session_host/leveler_ledger.rs:16-40]` |

### 2.9 通知机制

- 已注册 `tauri_plugin_notification::init()`（desktop feature）[SOURCE_VERIFIED src-tauri/src/lib.rs:769]
- Rust 侧 `NotificationExt` 使用点：`app/cc_notify.rs:133-170`（Claude Code 状态通知，dev 下回退 `osascript display notification`）、`diagnostics/cost_alert.rs:123`（成本预警）、`app/tray.rs:938-946`（网络提示）[SOURCE_VERIFIED]
- 前端 capabilities **没有** `notification:*` 权限，即前端 JS 不能直接发系统通知（能力只影响 JS 命令；Rust 直接调用不受限）[SOURCE_VERIFIED src-tauri/capabilities/default.json]
- 桌宠气泡走 `PetBubble` 事件（主窗口/宠物窗口共享）[SOURCE_VERIFIED src-tauri/src/app/events.rs:22-31]

### 2.10 配置管理与备份/还原

| 存储 | 形态/用途 | 证据 |
| --- | --- | --- |
| `app_settings` 表 | K/V：`agent_gateway.auto_start`、`agent_gateway.serve_bin`、`pet_memory`、`pet_chat_history`、迁移标记等；`storage::app_settings::{get,set}` | `[SOURCE_VERIFIED src-tauri/src/storage/app_settings.rs:5-23 src-tauri/src/app/gateway_manager.rs:14,56-66 src-tauri/src/app/agent_gateway.rs:24,439-472 src-tauri/src/app/commands/pet.rs:279,571,604]` |
| `gateway_settings` 单行 | 模型网关设置（含 `log_retention_days` 1..3650、auto_start、health_probe_enabled、cost_alert_* 等） | `[SOURCE_VERIFIED src-tauri/src/storage/gateway_settings.rs:8-9 src-tauri/src/storage/migrations.rs:716]` |
| `pet_settings` 表 | 桌宠设置（位置/可见/主动聊天等） | `[SOURCE_VERIFIED src-tauri/src/storage/migrations.rs:1155]` |
| `screenshot.json` | 截图设置文件（JSON，`read`/`settings` 校验保存目录/格式/快捷键） | `[SOURCE_VERIFIED src-tauri/src/screenshot/mod.rs:1-100]` |
| `clipboard/settings.json` | 剪贴板设置（tmp+rename 写） | `[SOURCE_VERIFIED src-tauri/src/clipboard/settings_file.rs:7-33]` |
| Network `profiles.json` + backup | 版本化配置；保存前复制旧文件到 `profiles.backup.json`，tmp+rename 原子替换；损坏文件报错不静默覆盖 | `[SOURCE_VERIFIED crates/muxlayer-network/src/store.rs:1-22,68-130]` |
| 客户端配置历史 `client_apply_history` | 每次 apply/disable/toggle/restore 前把盘上文件原文快照写入；保留 initial + 最近 10 条；支持一键回滚；`rollback_client_apply`、`list_client_apply_history`、`delete_client_apply_history`、`distinct_clients` | `[SOURCE_VERIFIED src-tauri/src/storage/apply_history.rs:1-25,77-250 src-tauri/src/tools/client_change.rs:1-110,289-340 src-tauri/src/app/commands/clients.rs:135-160,937-970]` |
| 配置导出/导入 `storage::config_backups`（名字与表无关） | 单文件 JSON：export(include_secrets) / import（**replace 语义**清空 providers/route_profiles/route_profile_providers 后重建）；分享码；前端 `ConfigBackup.tsx` | `[SOURCE_VERIFIED src-tauri/src/storage/config_backups.rs:1-24,69-160 src-tauri/src/app/commands/config.rs:9-55 src/pages/settings/ConfigBackup.tsx:28-120]` |
| `config_backups` 表 | 表在 migrations 中创建，但当前代码**无 INSERT/写入**（仅 diagnostics 健康检查/计数）——事实上的遗留/占位表 | `[SOURCE_VERIFIED src-tauri/src/storage/migrations.rs:952-964 src-tauri/src/diagnostics/checks.rs:58,107；rg 'INSERT INTO config_backups' 无结果]` |
| Instructions/MCP/Skills 备份 | instructions：快照参与 apply_history + `export_backup()/import`；MCP：`export_config(include_secrets)/import_config`；skills：`export_skills/import_skills` + zip 导入 | `[SOURCE_VERIFIED src-tauri/src/tools/instructions.rs:217-250 src-tauri/src/tools/mcp.rs:153-370 src-tauri/src/tools/skills.rs:561-660]` |

### 2.11 数据库存储（主库表清单）

主库 `agentgate.db`（rusqlite 0.43 bundled + r2d2 池 8，WAL、`busy_timeout=5000`、`foreign_keys=ON`、`synchronous=NORMAL`，`begin_write` 用 `BEGIN IMMEDIATE`）[SOURCE_VERIFIED src-tauri/src/storage/db.rs:19-41]。`storage/migrations.rs` `CURRENT_SCHEMA_VERSION = 12`；versioned migrations + 每次启动幂等的 `ensure_additive_tables/ensure_additive_columns`（纯新增表/列不 bump 版本）[SOURCE_VERIFIED src-tauri/src/storage/migrations.rs:11-70,115,511]。

主库 **23 张表**：

- 模型网关/配置：`providers`、`gateway_settings`、`request_logs`、`app_settings`、`route_profiles`、`route_profile_providers`、`provider_runtime_status`、`model_pricing`、`model_price_records`（自定义价格历史，`create_price_records_table` 在 migration 中创建）、`route_template_snapshots`、`config_backups`（未见写入）、`client_apply_history`、`pet_settings`
- Agent Gateway：`agent_sessions`、`agent_tasks`
- Session Host：`session_host_device`、`session_host_sessions`、`session_host_messages`、`session_host_conflicts`、`session_host_sources`、`session_host_scan`、`session_log_matches`、`session_host_operations`（`leveler_ledger::OPERATIONS_DDL`，migration 中执行，重启后保留 30 天 settled 记录）
- 证据：`[SOURCE_VERIFIED src-tauri/src/storage/migrations.rs:120-310,699-870,952-1050,1155; src-tauri/src/storage/pricing.rs:983-1003; src-tauri/src/session_host/leveler_ledger.rs:16-40]`

其他 SQLite：
- `~/.muxlayer/sessions.db`：表 `sessions`（模型网关 L2 会话缓存，0600；L1 内存 1000 条 / 64MB 字节预算）[SOURCE_VERIFIED src-tauri/src/gateway/session_store.rs:1-110]
- `app_data_dir/clipboard/history-v2.sqlite3`：表 `meta`、`entries`、`groups`、`group_members`（schema v2）[SOURCE_VERIFIED src-tauri/src/clipboard/store.rs:18-145]

### 2.12 操作记录 / 审计台账

- `request_logs`：模型网关请求日志（含 attempts、cost、trace、session_id、source 等），按 `log_retention_days` 每小时清理 + 条件 VACUUM（freelist 占比 >0.2 且距上次 ≥24h）[SOURCE_VERIFIED src-tauri/src/storage/request_logs/write.rs:28-62,407-450]
- `client_apply_history`：客户端配置改动前后快照 + rollback [SOURCE_VERIFIED src-tauri/src/storage/apply_history.rs:1-25]
- `session_host_operations`：CodeLeveler 控制命令台账（operation_id/kind/state/acknowledged_at 等）[SOURCE_VERIFIED src-tauri/src/session_host/leveler_ledger.rs:16-60]
- 无通用「清理/删除操作审计日志」；无用户操作日志表 [SOURCE_VERIFIED]

### 2.13 权限管理与安全边界

| 项 | 实际 | 证据 |
| --- | --- | --- |
| Tauri capabilities | 4 个 capability（见 §1.5）；主窗口只拿到 core/opener/updater/process/clipboard-text/autostart；无 shell/fs/dialog/notification 权限 | `[SOURCE_VERIFIED src-tauri/capabilities/*.json]` |
| 命令级来源校验 | `screenshot_*` 只允许 `main` 窗口；`shortcut_*` 只允许 `main`/`clipboard-settings` 窗口（`Webview::label()` 校验），其它窗口报 `*_forbidden` | `[SOURCE_VERIFIED src-tauri/src/screenshot/mod.rs:92-102 src-tauri/src/shortcuts/mod.rs:12-24]` |
| 本地令牌 | `ag_local_` + 40 位随机字母数字；token 文件 0600；`MUXLAYER_TOKEN` env 可覆盖；`ensure_token` 启动时生成；网关鉴权用 token | `[SOURCE_VERIFIED src-tauri/src/security/local_token.rs:1-100 src-tauri/src/lib.rs:908 src-tauri/capabilities/default.json]` |
| CLI 暴露面 | 非回环绑定且无 TLS 时启动告警；CLI `--api-key` 明文告警（支持 env/stdin 读取） | `[SOURCE_VERIFIED src-tauri/src/security/cli_exposure.rs:1-60]` |
| 密钥存储 | 主库 0600、WAL/SHM 0600、新建目录 0700；Network 节点凭据/订阅 URL 在 Keychain；导出的含密钥配置需显式勾选 | `[SOURCE_VERIFIED src-tauri/src/storage/db.rs:75-108 src-tauri/src/storage/config_backups.rs:1-20 crates/muxlayer-network/src/secret.rs:1-20]` |
| IPC 目录 | Agent Gateway socket 目录 0700、socket 0600，父目录不得是软链且属主必须当前用户；单实例锁 | `[SOURCE_VERIFIED src-tauri/src/agent_gateway/ipc.rs:160-215,525-700]` |
| 透明代理桥 | 校验对端代码签名要求（`identifier "<host>.transparent" and anchor apple generic and certificate leaf[subject.OU] = "<TEAM>"`；debug localStorage 可关） | `[SOURCE_VERIFIED src-tauri/src/app/network.rs:109-155]` |
| 脱敏 | `security/redaction.rs` 用于错误/诊断文本；`tools/secret_mask.rs`；README/pet 等 | `[SOURCE_VERIFIED src-tauri/src/security/mod.rs:1-4 src-tauri/src/tools/mod.rs:30]` |

### 2.14 原生系统调用与 helper 现状

- `objc2`/`objc2-app-kit`/`objc2-foundation`（macOS）：剪贴板 `NSPasteboard`、`NSRunningApplication`（取来源 app 图标）、自绘 `NSPanel`（clipboard 面板，`#[unsafe(super(NSPanel))]` + `msg_send!`）[SOURCE_VERIFIED src-tauri/src/clipboard/platform/macos.rs:1-120 src-tauri/src/clipboard/window/macos.rs:1-130]
- `core-foundation`（macOS）[SOURCE_VERIFIED src-tauri/Cargo.toml:136-137]
- C/ObjC 编译单元（`build.rs`）：`native/process_owner.c`（libproc `proc_pidinfo` 进程身份/父进程）、`native/transparent_host.m`（NetworkExtension `NETransparentProxyManager` + `OSSystemExtensionRequest`，回调 JSON）、`shortcuts/shortcut.m`（Carbon 全局热键）、`screenshot/macos.m`（ScreenCaptureKit/CG）、`screenshot/portal.c`（Linux GTK portal）、`clipboard/window/launch.m` [SOURCE_VERIFIED src-tauri/build.rs:1-74 src-tauri/native/process_owner.c:1-40 src-tauri/native/transparent_host.m:1-30]
- 外部命令：`/usr/bin/open`、`/usr/bin/osascript`、`/usr/bin/id`、`defaults`、`sips`、`/bin/ps`、`/bin/kill`、`ps`、`tasklist`、`taskkill`、`pkill`、`open -a`、`caffeinate`、`/sbin/route`、`netstat`、`nettop`、`sh`（测试）[SOURCE_VERIFIED rg 'Command::new\(' src-tauri/src crates/muxlayer-network/src]
- Helper / 独立进程：`agentgate-serve`（headless 网关 + agent-service + mcp-agent）；macOS `meshvia-utun-helper`（特权 TUN broker，签名/公证，`install-muxlayer-tun-helper.sh`）、`meshvia-macos-utun`、`meshvia-dev-host`、`meshvia-macos-exit-harness`；`transparent-extension`/`packet-tunnel-extension`（Swift System Extensions）[SOURCE_VERIFIED native/* scripts/build-macos-candidate.sh:320-345]

### 2.15 平台能力检测

- 截图：`ScreenshotStatus { authorized: Option<bool>, platform, shortcut_supported, error }`；macOS `mux_shot_authorized`/`mux_shot_permission`（ScreenCaptureKit）；`ScreenshotAction::{Start, Permission, Folder}`，Folder 用 ObjC 原生目录选择 [SOURCE_VERIFIED src-tauri/src/screenshot/mod.rs:48-60,104-130 src-tauri/src/screenshot/macos.rs:6-30]
- 剪贴板：`clipboard_request_paste_accessibility`、`clipboard_open_accessibility_settings`、`paste_dispatch_status`（macOS 辅助功能权限）；`clipboard_panel_diagnostics` [SOURCE_VERIFIED src-tauri/src/app/commands/clipboard.rs:354-380 src-tauri/src/clipboard/platform/mod.rs]
- 防休眠：`WakeStatus { supported, platform, ... }`；macOS `caffeinate -i [-d] -w <pid>`；其他平台？ `backend.rs` 仅 macOS 模块（见下）[SOURCE_VERIFIED src-tauri/src/wake/mod.rs:34-50 src-tauri/src/wake/backend.rs:5-55]
- Network Center：`TransparentStatus`/`TransparentHostStatus`（`embedded`、`host_entitlement`、`system_extension_install_entitlement`、`activation_state`、`identity_match`、`configured`、`enabled`）、`TunStatus`、`TunCoexistence`、`SystemProxyStatus`、`GatewayState`；TUN helper 安装命令 [SOURCE_VERIFIED src-tauri/src/app/commands/network.rs:1349-1400,1911-1980 crates/muxlayer-network/src/service.rs:331-410]
- 快捷键：`ShortcutConflict { owner, evidence: Registered|System|Configured|Unknown }` [SOURCE_VERIFIED src-tauri/src/shortcuts/mod.rs:42-53]
- macOS 平台判断在前端：`IS_MAC = /Mac/i.test(navigator.platform)`（TopBar 快捷键显示）；其余用 Tauri 返回的 `platform` 字段 [SOURCE_VERIFIED src/components/layout/TopBar.tsx:15-17]

### 2.16 国际化

- `src/lib/i18n.tsx`：`I18nProvider` + `useI18n`；locale `"en"|"zh"`，localStorage `agentgate_locale`，未设置按 `navigator.language`；`t(key, fallbackOrVars)` 支持 `{name}` 插值；切换同步 `document.documentElement.lang` [SOURCE_VERIFIED src/lib/i18n.tsx:1-115]
- 字典：`src/lib/i18n/define.ts` `MessageTable = Record<string, readonly [zh, en]>` + `pick`，缺一种语言编译失败；15 个消息文件（`messages/*.ts`，6,028 行）+ `en.ts`/`zh.ts` [SOURCE_VERIFIED src/lib/i18n/define.ts:1-12 src/lib/i18n/en.ts src/lib/i18n/zh.ts wc src/lib/i18n/messages]
- 新增页面需同时加 zh/en 两列 tuple 并可在 `tables` 数组登记 [SOURCE_VERIFIED src/lib/i18n.tsx:30-56]

### 2.17 UI 组件库与布局

真实组件（`src/components/ui/*`，全部导出在 `index.ts`）[SOURCE_VERIFIED src/components/ui/index.ts:1-6]：

| 组件 | 位置 | 说明 |
| --- | --- | --- |
| `Button`（kind default/primary/danger/danger-solid/ghost，`busy` 防重复） | `controls.tsx:17` | 圆角 7px，min-height 28px |
| `IconButton`（label/icon/busy） | `controls.tsx:45` | 28×28 |
| `Segmented<T>` | `controls.tsx:83` | 分段切换（aria-pressed） |
| `Switch`（role=switch） | `controls.tsx:124` | 开关 |
| `Tag`（Tone neutral/live/warn/bad/wait）、`Dot`、`TONE_TEXT` | `controls.tsx:148-200` | 状态标签/圆点 |
| `Notice`（tone + action） | `controls.tsx:203` | 内联提示条 |
| `Field`（label/hint/error，label htmlFor 关联）、`SettingRow` | `controls.tsx:227,265` | 表单行 |
| `Dialog`（portal，role=dialog，aria-modal，wide 680/默认 520，locked） | `overlays.tsx:27` | 弹窗 |
| `Menu`/`MenuItem`/`MenuDivider`（定位避让、键盘上下、ESC/点外） | `overlays.tsx:111-215` | 下拉菜单 |
| `Inspector`/`InspectorSection`（右侧详情栏，372px / narrow 288px，ESC 关闭） | `layout.tsx:8,67` | 详情侧栏（非遮罩 drawer） |
| `Blank`（空状态/错误通用）、`Loading`（骨架）、`LoadFailed`（错误+重试） | `layout.tsx:99,119,138` | Empty/Loading/Error 状态 |
| `useConfirm`（确认弹窗，run 抛错留在弹窗内显示） | `confirm.tsx:23` | 危险操作范式 |
| `UnsavedGuard`（离开/退出保护）、`Cost`、`BrandMark`/`ToolLogo` | `unsaved.tsx:10 cost.tsx:5 ToolLogo.tsx:12,44` | — |
| `Toast`（`toast(type,msg,{action})` + `ToastContainer`：success/error/warning，4s 自动消失、action 按钮、进度条） | `components/common/Toast.tsx:25,53` | 全局通知 |
| `ErrorBoundary`（页面级，重试+回首页） | `components/common/ErrorBoundary.tsx:1-70` | |
| `CommandPalette`（⌘K/Ctrl+K，导航/扩展/设置/网关/主题命令） | `components/common/CommandPalette.tsx:73` | |
| `CopyButton`/`CopyAction`/`FileButton`/`MarkdownContent`/`ShortcutDialog`/`UpdateChecker`/`useCloseGuard` | `components/common/*` | |
| `useDialogA11y`（ESC/Tab 焦点循环/焦点恢复/弹窗栈） | `src/lib/useDialogA11y.ts:12-75` | 无障碍底座 |
| `usePolling`（focus/visibilitychange 触发，`document.hidden` 跳过） | `src/lib/usePolling.ts:1-22` | 轮询惯例 |
| 剪贴板/桌宠独立 CSS | `src/clipboard/*.css`, `src/pet/*.css` | 独立窗口样式 |

### 2.18 主题与图标

- `src/index.css`（915 行）：Tailwind v4 `@theme` token（16 行起）——字体 `Geist`/`Geist Mono`（@font-face 1-14）；字号 `--text-xs 12/16, sm 13/20, base 15/24`；圆角 `--radius-md 8px, lg 12px`；颜色 token 浅色（`--color-bg #ffffff`、`card`、`card-secondary`、`hover`、`selected`、`border`、`border-strong`、`text-primary/secondary/muted`、`accent`、`on-accent`、`success/warning/error/info` 及 `*-soft`、`gateway`、`chart-1..3`、`line`、`sidebar`、`shade`、`sheet`）与深色覆盖（`[data-theme="dark"]` 85 行起，逐项对应）；surface shadow 变量（hairline/control/panel/pop）[SOURCE_VERIFIED src/index.css:1-140]
- 组件 class：`.btn`（5 种 `data-kind`）、`.form-input`、`.spinner`、`.tile`、`.card`/`.surface-panel`/`.desktop-page`、`.request-list`、`.route-card`、`.segments`、`.skeleton`、`.top-bar`、`.side-nav-item`、`.app-main`、`.inspector` 等 [SOURCE_VERIFIED src/index.css:176-915]
- 深浅色：`theme.ts` `ThemePreference = light|dark|system`，localStorage `agentgate_theme`（旧配色名迁移），`applyStoredTheme()` 设 `data-theme`，`watchSystemTheme()` 监听系统，`setThemePreference()` 派发 `agentgate-theme-changed`；`main.tsx` 启动时应用；TopBar 与 Settings/General 均可切换 [SOURCE_VERIFIED src/lib/theme.ts:1-60 src/main.tsx:22-24 src/components/layout/TopBar.tsx:20-29]
- 图标：`lucide-react`（唯一图标库），全局 `.lucide { stroke-width: 1.5 }` [SOURCE_VERIFIED package.json:45 src/index.css:539-541]
- 对比度/减弱动效由 `scripts/test-ui-css.mjs` 守卫 [SOURCE_VERIFIED]

### 2.19 桌面导航 / Shell

- `AppShell`：`h-screen w-screen overflow-hidden bg-sidebar` → `Sidebar` + `main.app-main`（container `main`，8px 外边距、圆角 12px、surface-panel 阴影）内 `TopBar` + `ErrorBoundary(key=一级section)` + `Suspense(Loading)` + `Outlet` + `QuitDialog` + 懒加载 `CommandPalette`；监听 `gatewayActivityChanged`/`petGatewayStateChanged` 事件 + `usePolling(refresh, 10s)` [SOURCE_VERIFIED src/components/layout/AppShell.tsx:24-95]
- `Sidebar`：宽 240px / 紧凑 56px（`useSidebarCompact`：手动选择优先，否则窗口 ≤1000px 自动收窄，localStorage `agentgate_sidebar_collapsed`）；`PRIMARY_NAV`、工具区（客户端列表 + 状态点）、底部 `GatewayMenu` + 设置；会话等待数角标 [SOURCE_VERIFIED src/components/layout/Sidebar.tsx:24-140 src/store/sidebar.ts:1-45]
- `TopBar`（48px）：页面标题（按 pathname 分支）、面包屑（diagnostics/pet chat/extensions）、请求页与 Agents 页的次级链接、命令搜索按钮（⌘K）、主题切换、首页「接入」按钮 [SOURCE_VERIFIED src/components/layout/TopBar.tsx:31-125]
- 页面模式：`desktop-page-header` + `surface-panel` 内容卡；列表/详情常用两栏（列表 + `Inspector`），窄容器下 `.inspector` 变为绝对定位覆盖（`@container main (max-width: 940px)`，index.css:523；另有 820/650 断点，867/889）[SOURCE_VERIFIED src/index.css:515-535,867-893]
- 设置/扩展/网络中心子导航模式：设置左侧竖向 nav（≤840px 变顶部横向）；扩展 `segments` 顶部 NavLink 页签；NetworkCenter 顶部两组 icon NavLink（groups：proxy/activity/routing/debug/settings）[SOURCE_VERIFIED src/pages/SettingsHome.tsx src/pages/Extensions.tsx:1-40 src/pages/network/NetworkCenter.tsx:36-48]

### 2.20 前后端通信

- 常规：`src/lib/api.ts` 包装 `bindings.ts` 的 `commands.*`（`unwrap` 抛 `AppError`）；页面大多经 api.ts [SOURCE_VERIFIED src/lib/api.ts:1-60]
- Network：`src/lib/networkApi.ts` 统一 `unwrapJson`/`unwrapValue`/`errorText`（Rust 返回 JSON 字符串）[SOURCE_VERIFIED src/lib/networkApi.ts:1-235]
- 事件监听：`src/lib/bindings.ts` `events` 对象；`AppShell`/`PetNavigation`/`NetworkCenter`（`listen("network://deeplink")` 直接用 `@tauri-apps/api/event`）[SOURCE_VERIFIED src/components/layout/AppShell.tsx:40-60 src/app/App.tsx:66-76 src/pages/network/NetworkCenter.tsx:57-95]
- 前端数据刷新：zustand stores（`src/store/*`）+ `usePolling` 10s/自定义周期 + 事件触发 [SOURCE_VERIFIED]

### 2.21 MCP 能力（客户端配置 vs 服务端，需纠正常见假设）

- `src-tauri/src/tools/{mcp,mcp_change,mcp_store}.rs`：**客户端 MCP 配置管理**（读写 Claude/Codex/OpenCode/Gemini/AtomCode/Kimi/Grok/DeepSeek Harness/CodeLeveler 的 MCP 配置，mask 密钥、跨客户端同步、导入导出），**不是** MCP 服务端 [SOURCE_VERIFIED src-tauri/src/tools/mcp.rs:1-60,153-370 src-tauri/src/tools/mod.rs:19-21]
- `src-tauri/src/agent_gateway/mcp.rs`：**是 MCP stdio Server**（JSON-RPC 2.0，协议版本 2024-11-05/2025-03-26/2025-06-18），但只在 headless `agentgate-serve mcp-agent` 子命令中运行，把 Agent Service（经 Unix socket IPC）暴露为 MCP 工具；桌面应用本身不启动 `mcp-agent`，而是把 `muxlayer` MCP 条目写入 CodeLeveler/Pi 的配置（command=`agentgate-serve`，args=`["mcp-agent"]`）[SOURCE_VERIFIED src-tauri/src/agent_gateway/mcp.rs:1-70 src-tauri/src/cli/serve.rs:193-196,568-581 src-tauri/src/app/agent_gateway.rs:24,1290-1320]

### 2.22 文件监听

- **不存在**：无 `notify`/FSEvents/DispatchSource/kqueue/inotify 依赖或实现（`Cargo.lock` 无 `notify`）[SOURCE_VERIFIED src-tauri/Cargo.lock rg 'notify' 仅匹配 notify_* 名称函数]
- 近似能力：剪贴板用 800ms 轮询 `NSPasteboard::changeCount()`（`POLL_MS=800`，`ensure_poll`）；Network TUN 用 macOS SystemConfiguration 动态网络事件 `NativeNetworkMonitor`（不是文件监听）；`BundleIdCache` 内存缓存；`AppFrame`/页面用 `usePolling` [SOURCE_VERIFIED src-tauri/src/clipboard/runtime.rs:25,556-590 src-tauri/src/clipboard/platform/macos.rs:49-51 crates/muxlayer-network/src/service.rs:1366-1400]

### 2.23 任务计划 / 定时

- 只有进程内 tokio 定时循环（见 §2.8 表），无持久化调度器、无 cron/launchd 注册（autostart 仅随登录启动应用）；无延迟重试队列 [SOURCE_VERIFIED]
- 退出保护：`QuitGuard` + `QuitRequested` 事件询问未保存修改 [SOURCE_VERIFIED src-tauri/src/app/quit.rs:1-100 src-tauri/src/lib.rs]

### 2.24 大列表渲染

- **无虚拟列表库**（无 `react-window`/`react-virtual`）。现有做法：
  - 增量窗口切片 + “显示更多”按钮：Network `RuleEditor` 每次 +100；`Connections` 网关/系统各默认显示 200 行（+200）；`Processes` 默认 200（+200）；有 `LargeDataset.test.tsx` 锁定（150 条规则→100 可见；250 连接→200 可见）[SOURCE_VERIFIED src/pages/network/shared.tsx:534-570,708-720 src/pages/network/Connections.tsx:156-160,331-335,770-780 src/pages/network/Processes.tsx:105-110,455-465 src/pages/network/LargeDataset.test.tsx:1-70]
  - 服务端游标分页：Sessions `SessionListQuery` 默认 50 上限 100，`useSessionList.loadMore` 追加去重 [SOURCE_VERIFIED src/pages/sessions/useSessionList.ts:137-165 src-tauri/src/session_host/model.rs:6-10]
  - 服务端 offset 分页：Requests `PAGE_SIZE = 100`，`useRequestList` 整页重读 + 事件触发更新（有人阅读时不插新行）[SOURCE_VERIFIED src/pages/requests/model.ts:13 src/pages/requests/useRequestList.ts:22-100]
  - Agent tasks：offset 分页（`useTasks`/`TASK_PAGE`）[SOURCE_VERIFIED src/pages/agents/TaskList.tsx:1-40 src/pages/agents/useTasks.ts]
  - 表格渲染：页面直接用原生 `<table className="request-list">`（Requests 等 13 处）或网格/flex 行，无通用 Table 组件 [SOURCE_VERIFIED rg '<table' src/pages]

### 2.25 现有「删除/清理/备份/还原/回收」能力清单

| 功能 | 现状/行为 | 可回收性 | 证据 |
| --- | --- | --- | --- |
| 客户端配置提交 | `preview`（指纹）→ `execute`（比对指纹）→ `with_config_backup`/`with_snapshot_backup`：先插 `client_apply_history` 快照，再原子写；失败丢弃历史；每次写前锁 `lock_client_configs` | 可回滚（历史/rollback），并写入 `<client>_official/` 官方配置备份 | `[SOURCE_VERIFIED src-tauri/src/tools/client_change.rs:1-110,289-340 src-tauri/src/storage/apply_history.rs:1-25]` |
| 客户端历史回滚/删除 | `rollback_client_apply`、`delete_client_apply_history`、`list_client_apply_history`；HistoryDialog 删除前 useConfirm | 回滚前也再存快照（可再撤销） | `[SOURCE_VERIFIED src-tauri/src/app/commands/clients.rs:937-970 src/pages/extensions/instructions/HistoryDialog.tsx:21-120]` |
| 连接客户端/切回官方 | `preview_client_change`/`execute_client_change`（连接/切换/恢复统一入口），`toggle_*_provider`、`*_restore` 系列命令 | 有快照 | `[SOURCE_VERIFIED src-tauri/src/app/commands/clients.rs:135-160 src-tauri/src/tools/client_change.rs]` |
| 删除会话 | `delete_session`：`request_logs::delete_by_session` + Claude/Codex `delete_session_file` (`fs::remove_file`) | **不可恢复**（直接 unlink 原生 jsonl） | `[SOURCE_VERIFIED src-tauri/src/app/commands/logs.rs:76-91 src-tauri/src/session_sync/claude.rs:300-312 src-tauri/src/session_sync/codex.rs:204-216]` |
| 请求日志清理 | 每小时按 `log_retention_days`（1..3650）`DELETE WHERE timestamp < cutoff`，条件 VACUUM（freelist > 0.2 且距上次 ≥24h）；用户“清空” `clear_request_logs` 全表 DELETE + VACUUM（在阻塞池执行） | 不可恢复；有确认弹窗 | `[SOURCE_VERIFIED src-tauri/src/storage/request_logs/write.rs:28-62,407-450 src-tauri/src/app/commands/logs.rs:123-130 src/pages/settings/Data.tsx:40-95]` |
| 剪贴板清理 | `clipboard_cleanup_preview(scope, include_favorites)` 生成 `token`（按窗口 pending）+ `clipboard_cleanup_confirm(token)` 二次校验（防止范围/收藏变化）；`clipboard_reset_history`；`clipboard_storage_stats` 返回 `disk_bytes`；`clipboard_mutate` 有 undo batch；QuickCleanupDialog 支持 1h/3h/6h/1d | 不可撤销（文案明示“无法撤销”），收藏保护；reset 有确认 | `[SOURCE_VERIFIED src-tauri/src/clipboard/store.rs:972-1050,1115 src-tauri/src/app/commands/clipboard.rs:185,324-345,383 src/clipboard/QuickCleanupDialog.tsx:20-150]` |
| Skills 删除 | `delete_skill(source,id)` → `fs::remove_file` link / `fs::remove_dir_all` 目录 | **不可恢复** | `[SOURCE_VERIFIED src-tauri/src/tools/skills.rs:370-405 src-tauri/src/app/commands/instructions_skills.rs:171-175]` |
| Instructions | 写入前快照进 apply_history；历史恢复（`kind: restore`）；导出/导入 JSON | 可恢复/可备份 | `[SOURCE_VERIFIED src-tauri/src/tools/instructions.rs:114-250 src/pages/extensions/instructions/HistoryDialog.tsx]` |
| Provider 删除 | `delete_provider`；有 `preview_provider_delete`（被线路引用时需替换） | 不可恢复（需确认） | `[SOURCE_VERIFIED src-tauri/src/app/commands/providers.rs:237-260 src-tauri/src/app/commands/route_profiles.rs]` |
| Route Profile 删除 | `delete_route_profile`（默认 profile 禁止删）、模板快照 rollback | 有模板回滚 | `[SOURCE_VERIFIED src-tauri/src/storage/route_templates.rs:641 src-tauri/src/app/commands/route_profiles.rs]` |
| 配置导入 | `import_config_json` replace 语义覆盖 providers/route_profiles | 覆盖不可撤销 | `[SOURCE_VERIFIED src-tauri/src/storage/config_backups.rs:1-20,125-160]` |
| Network 清理 | `network_delete_profile`、`network_delete_subscription`、`network_module_remove`、`network_https_debug_remove_ca`、`network_https_debug_clear_capture`、`network_clear_dns_cache`、`network_transparent_uninstall`；配置保存有 backup JSON | 视对象而定（配置有 backup） | `[SOURCE_VERIFIED src-tauri/src/app/commands/network.rs:195,319,2057,2104,2122,2173,1956 crates/muxlayer-network/src/store.rs:108-140]` |
| 桌宠记忆 | 托盘 `pet_reset_memory` 写 `{}` + `PetMemoryReset` 事件 | 不可恢复 | `[SOURCE_VERIFIED src-tauri/src/lib.rs:737-742 src-tauri/src/app/commands/pet.rs:571]` |
| 废纸篓/回收站 | 桌面端**不存在**；仅 `crates/meshvia-desktop/src/local_fs.rs::trash` 把单个路径移到 `~/.Trash`（冲突加 ` 1,2…`，拒绝根路径，rename），无调用方；`NSFileManager` 未使用 | （workspace 内可用但未接线） | `[SOURCE_VERIFIED crates/meshvia-desktop/src/local_fs.rs:120-150；rg 'local_fs::|trash(' 无 src-tauri 调用]` |
| 卸载应用/系统缓存清理/大文件 | **不存在** | — | `[SOURCE_VERIFIED rg]` |

### 2.26 其他可复用模块（剪贴板/截图/快捷键/桌宠）

- 剪贴板：独立 SQLite 历史、搜索、分组、收藏、多窗口（面板/设置）、轮询 `changeCount`（800ms）、粘贴目标/辅助功能权限、快速清理、统计；约 10 个文件 + 49 个命令 [SOURCE_VERIFIED src-tauri/src/clipboard/* src-tauri/src/app/commands/clipboard.rs]
- 截图：跨平台 `screenshot/{macos,windows,linux}.rs` + runtime，设置存 `screenshot.json`，全局热键、授权检测、目录选择 [SOURCE_VERIFIED src-tauri/src/screenshot/*]
- 快捷键：共享冲突检测/录制 runtime，macOS Carbon / Windows RegisterHotKey / Linux 分支 [SOURCE_VERIFIED src-tauri/src/shortcuts/*]
- 桌宠：独立透明窗口、托盘、气泡事件、聊天、记忆（app_settings）[SOURCE_VERIFIED src-tauri/src/lib.rs:1025-1090 src/pages/PetChat.tsx src/pet/*]

---

## 3. 架构接入点评估

### 3.1 清理核心放在哪里：选项对比

| 方案 | 优点 | 缺点 | 结论 |
| --- | --- | --- | --- |
| A. `src-tauri/src/cleanup/` 独立模块（+ `app/commands/cleanup.rs`） | 直接复用 `AppState/DbPool/migrations/AppError/run_blocking/events/fsutil`；可直接用 Tauri 窗口 label 权限校验、`tauri-plugin-*`、`objc2`/`libc`（src-tauri 未 forbid unsafe）；在 `#[cfg(feature="desktop")]` 下天然不进 `agentgate-serve --features cli`；改动最小，和 clipboard/screenshot 同等模式 | 逻辑与 `agentgate_lib` 绑定，CLI 或其他 crate 无法直接复用；模块大时要自己保持内部分层 | **R0 首选**（若要快速接入现有壳层） |
| B. 根 workspace 新 crate `crates/muxlayer-cleanup` + 薄 Tauri 适配 | 与 `muxlayer-network` 同构（纯 Rust、可单测、可被 CLI/未来 MeshVia 复用、`unsafe_code="forbid"` 强制安全）；可用 `tokio_util::CancellationToken` 等根 workspace 依赖 | 不能依赖 `agentgate_lib` 的 storage/errors/AppState（crate 依赖方向只能是 src-tauri → crate）；需自带 store/错误模型并在 commands 里 `to_app` 映射（network 已有先例）；若需 objc2/unsafe 或 Tauri 能力则受限（可不写 unsafe，用 std/外部命令/安全 crate） | 若清理规则引擎预期跨端复用/独立演进 → 选 B；否则 A 更省事 |
| C. 独立进程 / Helper | 可做特权/FDA/强隔离扫描；崩溃不影响主进程 | 需 IPC、签名公证、权限申请、安装器、生命周期管理（成本参照 `meshvia-utun-helper`）；R0 无 root 需求（用户级扫描/移入废纸篓足够）；无现成通用 helper 框架 | R0 **不推荐**；仅未来要做系统级/root 清理时再评估 |

推荐（`[INFERRED]`）：**R0 用 A（`src-tauri/src/cleanup/` 模块）**，内部分两层：`cleanup::core`（纯规则/扫描/安全策略，不依赖 tauri，可被单测）与 `cleanup::platform`（`#[cfg(target_os)]` 适配：trash/权限/volume）；`app/commands/cleanup.rs` 只做参数校验 + 调 core + 映射错误 + 发事件。若后续需要被 MeshVia/CLI 复用，把 `cleanup::core` 原样搬成 `crates/muxlayer-cleanup`（无 unsafe），Tauri 侧变成 adapter。代码放置不要放到 `app/` 里混命令（现有 `app/network.rs` 与 `app/commands/network.rs` 的分层可参照）。

### 3.2 可直接复用的现有底座

- **状态与存储**：`AppState.db`（`DbPool`）+ `storage::db::init_database` + `migrations`（当前 v12；新表走 `ensure_additive_tables` 或 bump v13）+ `storage::app_settings`；重 I/O 用 `runtime::db_blocking`/`commands::run_blocking` [SOURCE_VERIFIED src-tauri/src/app/state.rs:6-16 src-tauri/src/storage/migrations.rs:11,115 src-tauri/src/storage/app_settings.rs:5-23 src-tauri/src/runtime.rs:33-65]
- **错误模型**：`AppError` + `codes.rs` 常量；前端 `api.ts` 归一化与 Toast/LoadFailed 展示 [SOURCE_VERIFIED src-tauri/src/errors/mod.rs:7-90]
- **IPC/bindings**：`#[tauri::command] + #[specta::specta]` 在 `collect_commands!` 登记，`cargo test` 自动更新 `src/lib/bindings.ts`；前端可直接用 `commands.xxx` 或封装 `api.ts` [SOURCE_VERIFIED src-tauri/src/lib.rs:530-560]
- **事件**：在 `app/events.rs` 加 struct + `collect_events!`；节流参考 `forward_gateway_activity` 200ms 合并 [SOURCE_VERIFIED src-tauri/src/app/events.rs src-tauri/src/lib.rs:616-628]
- **文件工具**：`fsutil::atomic_write`（重写配置/日志）、`lock_client_configs`（若清理会碰客户端配置）；`tools/secret_mask` [SOURCE_VERIFIED src-tauri/src/fsutil.rs:48-160]
- **两阶段确认范式**：剪贴板 `cleanup_preview(token)` → `cleanup_confirm(token)`（重新校验范围）；客户端配置 `preview(fingerprint)` → `execute(expected_fingerprint)`；前端 `useConfirm` 二次确认 [SOURCE_VERIFIED src-tauri/src/clipboard/store.rs:972-1070 src-tauri/src/tools/client_change.rs:66-100]
- **安全/权限**：webview label 校验（screenshot/shortcuts 的 `check_caller`）；0600/0700 文件权限约定；`AppError` 结构化 detail；导出文件用 `save_export_file`（写 Downloads，重名加序号）[SOURCE_VERIFIED src-tauri/src/screenshot/mod.rs:92-102 src-tauri/src/app/commands/window.rs:35-100]
- **可回收相关**：`storage::apply_history`（快照/回滚/trim）、`storage::request_logs::{clear,cleanup_older_than}`（含 VACUUM 阈值策略）、`meshvia-desktop::local_fs::trash`（可作为废纸篓实现参考或在新 cleanup 模块内实现，需注意依赖方向：src-tauri 只直接依赖 muxlayer-network，若要调用 meshvia-desktop 需新增依赖）[SOURCE_VERIFIED src-tauri/src/storage/apply_history.rs src-tauri/src/storage/request_logs/write.rs:407-450 crates/meshvia-desktop/src/local_fs.rs:120-150]
- **后台运行时/取消**：`runtime::spawn`、`tokio_util::CancellationToken`（src-tauri 的 Cargo 依赖里没有 `tokio-util` 直接声明，需新增依赖或复用现有 `tokio::sync::watch/oneshot/Notify`）；`muxlayer-network` 的 `CancellationToken + JoinHandle` 组织形式可照抄（若在 workspace crate 里直接可用 `tokio-util` workspace 依赖）[SOURCE_VERIFIED src-tauri/Cargo.toml:60-158 crates/muxlayer-network/Cargo.toml:34 crates/muxlayer-network/src/service.rs:40,401-402,1224-1400]
- **前端**：`AppShell/Sidebar/TopBar` 路由外壳、`useResource`（骨架加载/静默轮询/竞态序号）、`usePolling`、`Toast`、`useConfirm`、`Dialog`、`Inspector`、`Blank/Loading/LoadFailed`、`useDialogA11y`、`CommandPalette`（加导航项即出现）、i18n（同时写 zh/en）、theme token（自动适配深色）[SOURCE_VERIFIED src/pages/network/shared.tsx:28-100 src/components/ui/*]
- **测试**：vitest + RTL 页面测试（`renderPage`/`renderWithProviders` 在 `src/components/test-utils.tsx`）、`test-ui-css.mjs` 对比度守卫、Rust `#[cfg(test)]` 单测（临时 HOME + 内存 SQLite 范式：`test_utils::{setup_temp_home, FS_LOCK}`）[SOURCE_VERIFIED src/components/test-utils.tsx src-tauri/src/app/commands/mod.rs:50-140]

### 3.3 必须新建的底座（现有不存在的部分）

1. **任务/作业模型与持久化**：`cleanup_jobs`（id, kind, status, phase, created/started/finished, summary, error, result_json）与可选 `cleanup_jobs_items`/审计表——现有只有 `agent_tasks`，与清理语义/状态机不匹配。
2. **任务管理器与取消句柄**：`CleanupManager`（`Arc<CleanupService>`，放 `AppState` 或 `app::network` 式独立 state）持有当前 job 的 `CancellationToken`/`JoinHandle`/`watch::Sender<Progress>`；提供 start/cancel/get/list；单飞/并发上限（例如 1 个扫描任务）。
3. **节流进度事件**：现有事件只有状态版本号；需要 `CleanupProgress`/`CleanupJobChanged` 事件（扫描阶段、已扫条目/字节、当前路径、删除进度）+ 200ms 级合并，以及前端 `listen` 桥接。
4. **递归扫描器**：带深度上限、symlink 策略（默认不跟随、环检测）、权限错误收集（不是静默跳过）、不可访问根上报、取消检查点、可选并行（无 `rayon` 依赖，需评估引入 `walkdir`/`jwalk` 或手写栈）；`std::fs::read_dir` 手写循环不足以防全盘。
5. **体积/时间统计原语**：目录树大小累计（硬链接/稀疏文件不计、inode/dev 去重需自建）、`human_size` 格式化（现有只有网络 `formatBytes` 前端，后端无统一格式化）、mtime/atime 读取辅助。
6. **磁盘/卷信息**：`statvfs`/`getmntinfo`/Windows `GetDiskFreeSpaceExW` 封装（或引入 `sysinfo`/`fs2`）——目前完全没有。
7. **安全路径策略与保护名单**：可清理根白名单（`~/Library/Caches`、`~/Library/Logs`、`~/Library/Application Support/<app>/Cache`…）、禁删名单（`/System`、`~`、`/Applications` 整目录、`~/Library/Preferences` 等）、路径必须绝对且 canonicalize 落在白名单内、拒绝软链逃逸/根路径/`..`；NUL/长度校验。现有仅 `local_fs::absolute()` 做了绝对路径与 NUL 校验，无白名单。
8. **回收站实现**：桌面端无 Trash；需 macOS `~/.Trash` 迁移（可参考/移植 `meshvia-desktop::local_fs::trash`，处理跨卷 rename→copy+unlink、同名冲突、目录）、Windows 回收站 API、Linux XDG trash；以及「永久删除」显式二次确认。
9. **操作审计/撤销记录**：扩展 `cleanup_jobs` 保存被移走路径（供“恢复”或清理历史），或独立 `cleanup_actions` 表（时间、kind、路径、大小、结果、是否可恢复）；现有 `client_apply_history` 仅客户端配置。
10. **选择目录/文件的原生对话框**：无 `tauri-plugin-dialog`；现状是 HTML `<input type=file>`（FileButton）与各 feature 各自的原生选择器（截图 Folder、剪贴板 pick_application）。清理中心要「选择要扫描的目录/排除目录」需新增通用选择能力（加插件或复用/抽公共原生包装）。
11. **UI 增量组件**（见 §4.5）：Table（排序/多选/虚拟滚动）、Tree/勾选树、Progress bar、Drawer（可选）、统一 EmptyState、Tabs、Pagination、Checkbox 样式包装。
12. **可选：定时清理调度器**：如需「每周自动清理」，现有只有硬编码 tokio 循环（如 session_host 30s），需要持久化计划表 + 开关；R0 建议不做，默认关闭。

### 3.4 与 Agent Gateway / Network Gateway 的解耦方式

- **模块依赖方向**（建议）：
  - `cleanup` 只依赖 `storage::{db, migrations, app_settings}`、`errors`、`fsutil`、`runtime`（如需事件则 `app::events`）；**不得** `use crate::agent_gateway::*` / `crate::gateway::*` / `muxlayer_network::*` / `meshvia_*`。
  - 需要「清理哪些会话日志/应用缓存」这类领域知识时，通过可注入的规则提供者（trait）或只读查询现有 DB 表（`session_host_sessions`、`request_logs`）——不要直接调用 session_host 扫描或 Agent Service。
  - 若放根 workspace crate（方案 B），crate 之间保持 `muxlayer-cleanup` 不依赖 `muxlayer-network`/`meshvia-*`，只依赖 serde/tokio/（新增）fs 库，避免把 Network Center 的 meshvia 依赖树拖进清理。
- **Feature gate**：
  - `src-tauri` 侧：新模块放在 `#[cfg(feature = "desktop")]` 下（`tools`/`clipboard`/`screenshot` 同款）；如新增依赖（如 `walkdir`, `trash`），在 `Cargo.toml` 加独立 feature（例如 `cleanup`，加入 `default`），使 `--no-default-features --features cli` 不编译、不增加 headless 体积。
  - 根 workspace 侧：新 crate 用 `[lints] workspace = true` 即自动 `unsafe_code = "forbid"`；若需要 `libc`/objc2 系统调用，要么只写安全封装（不 unsafe），要么把这部分放回 `src-tauri/src/cleanup/platform/`（那里允许 unsafe）。
- **运行隔离**：
  - 清理重 I/O 不进 tokio worker：统一 `spawn_blocking`（或专门的有界线程池），循环内检查 `CancellationToken`；不 sleep 在 async worker；不触碰网关热路径（不锁 DB 长事务，扫描先落临时文件/内存，写库用短事务）。
  - 事件仅通知 UI；不向 Agent Gateway / Model Gateway 注册任何回调。
  - 数据表独立命名（`cleanup_*`），不修改 `providers/request_logs/agent_*` 结构；若清理 request_logs 只调用现有 `storage::request_logs::clear/cleanup_older_than`。
  - 不要像 NetworkService 那样在 `lib.rs::setup` 里 `spawn` 常驻 2s 循环；Network Center 的 `start_background` 是反例（启动即观测/探测），清理中心应 **lazy init**（见 §3.6）。

### 3.5 macOS 权限现状

- **Tauri capabilities**：仅窗口/插件权限，不含文件系统、shell、dialog、notification；文件系统访问全部走 Rust 命令（无 Tauri fs scope 限制）[SOURCE_VERIFIED src-tauri/capabilities/*.json]
- **Info.plist**：主应用当前只有 `muxlayer` URL scheme，没有任何 `NS*UsageDescription`（如 `NSAppleEventsUsageDescription`、`NSDesktopFolderUsageDescription` 等）[SOURCE_VERIFIED src-tauri/Info.plist]
- **Hardened Runtime / Entitlements**：发布脚本对 `agentgate-serve` 与主应用（含嵌套扩展）使用 `--options runtime`；普通构建主应用**没有** entitlements 文件；只有嵌入 transparent/TUN extension 时套用 `packaging/macos/{transparent,tun}/*.entitlements.template`（`com.apple.developer.networking.networkextension` + `com.apple.developer.system-extension.install`），并做 notarize/staple [SOURCE_VERIFIED scripts/release-macos.sh:79-108 scripts/build-macos-candidate.sh:320-345]
- **App Sandbox**：未启用（无 App Sandbox 配置）；因此可访问用户目录（受 TCC 保护目录除外）[INFERRED]
- **TCC/隐私影响**：读取/删除 `~/Library` 下多数缓存无需授权；`~/Desktop`、`~/Documents`、`~/Downloads` 及「完全磁盘访问」目录会触发 TCC；`osascript`/`open` 可能触发自动化/通知权限；截图需 ScreenCaptureKit 授权；剪贴板粘贴需辅助功能权限（已有检测/跳转设置命令）[INFERRED + SOURCE_VERIFIED src-tauri/src/screenshot/macos.rs:22-30 src-tauri/src/app/commands/clipboard.rs:354-380]
- **废纸篓**：将文件移动到 `~/.Trash` 可恢复；跨卷/权限错误需报错。`meshvia-desktop::local_fs::trash` 只支持同卷 rename + 冲突重命名 [SOURCE_VERIFIED crates/meshvia-desktop/src/local_fs.rs:127-149]
- 结论：清理中心 R0 保持**用户级权限、无 entitlement 变更、无 sandbox**；仅对受限目录做权限错误上报（`permission_denied` 而非静默跳过）；如需「完全磁盘访问」，后续版本再在 UI 引导到系统设置（不强制）[INFERRED]。

### 3.6 清理功能关闭/未打开时的资源占用与不阻塞 Desktop 机制

- 现状可借鉴：
  - 按需加载页面（路由 `lazy`），未打开时不执行页面轮询；`usePolling` 在 `document.hidden` 时跳过 [SOURCE_VERIFIED src/app/App.tsx src/lib/usePolling.ts:8-14]
  - 重活统一进 `spawn_blocking`/`run_blocking`（UI 命令不阻塞主线程）[SOURCE_VERIFIED src-tauri/src/app/commands/mod.rs:41-50]
  - 可选功能在 setup 中按 feature 才启动（`clipboard-history`/`screenshot`），且可 `enabled=false` 时轮询直接返回 [SOURCE_VERIFIED src-tauri/src/lib.rs:804-830 src-tauri/src/clipboard/runtime.rs:85-100,556-600]
- 需避免的现有反例：`NetworkManager::open` 在 setup 里同步打开并 `spawn(service.start_background())`（2s observer / 2s probe / 1s quota 常驻）；`network_apps_view`/`network_processes_view` 每次全量 `ps`/目录扫描 [SOURCE_VERIFIED src-tauri/src/lib.rs:870-886 crates/muxlayer-network/src/service.rs:1224-1340]
- 清理中心建议：
  1. **不在 setup 启动任何扫描/定时任务**；`CleanupManager` 首次收到 cleanup 命令时惰性创建（`OnceLock`/`Mutex<Option<Arc<…>>>`，仿 `NetworkManager::service()` 的惰性错误暴露）。
  2. 扫描任务用专门的有界并发（默认 1 个运行 + 可选用户暂停/取消），`CancellationToken` + `JoinHandle`，ABI 明确取消语义（停止扫描、已执行删除不回滚 → 在 UI 清晰说明）。
  3. 扫描器按目录批量让出（例如每 N 个条目 `tokio::task::yield_now` 或分块 `spawn_blocking`），IO 优先级低但**不要**人为加长 sleep；可读取 `CancellationToken` 每目录/每文件检查。
  4. 进度事件节流 200ms（复用 `forward_gateway_activity` 模式）+ 只给当前页面/相关窗口发；未打开页面不触发任何扫描。
  5. 退出/关闭窗口：取消运行中 job（`QuitGuard`/窗口 hide 不杀进程 → 可在 hide 时 `cancel` 或允许后台完成但减频）；不在 app 隐藏时轮询。
  6. 控制器/服务只持所有权重数据（规则表/结果摘要），大目录条目不入内存全量（分页/游标/落库或按页返回）。

### 3.7 未来 Windows / Linux 扩展空间

- 现有跨平台抽象：
  - 按 OS 分文件的 `platform/{macos,windows,stub}` + `runtime.rs` 统一入口（clipboard、screenshot、shortcuts）[SOURCE_VERIFIED src-tauri/src/clipboard/platform/mod.rs:5-17 src-tauri/src/screenshot/runtime.rs:6-12]
  - `cfg(unix)`/`cfg(windows)` 细分支（process_detect、process_owner、fsutil 权限、db 权限）；`windows-sys` 已按功能启用（Foundation/Power/Threading/WindowsAndMessaging/Controls_Dialogs/KeyboardAndMouse/DataExchange/Graphics_Gdi/LibraryLoader/Com/SystemInformation/Shell_Common/HiDpi）[SOURCE_VERIFIED src-tauri/Cargo.toml:144-158]
  - workspace 侧：`meshvia-platform`、`muxlayer-native-tun`（仅 macOS 实现）、`native/windows`、`native/linux` [SOURCE_VERIFIED Cargo.toml:3-30]
- 清理中心跨平台设计建议（`[INFERRED]`）：
  - 扫描/规则/作业模型完全平台无关；平台差异集中在 `platform/{macos,windows,linux}.rs` + `stub.rs`：
    - 废纸篓：macOS `~/.Trash`；Windows `SHFileOperation`/`IFileOperation`（或 `trash` crate 封装）；Linux XDG Trash（`~/.local/share/Trash`）。
    - 缓存/日志路径发现：macOS `~/Library/Caches`、`~/Library/Logs`、`~/Library/Application Support/*/Cache`；Windows `%LOCALAPPDATA%`/`%APPDATA%`/`%TEMP%`；Linux `~/.cache`、`~/.local/share`、`/var/tmp`。
    - 卷信息：`statvfs`（unix）/`GetDiskFreeSpaceExW`（windows）。
  - 构建/测试：现有 CI 仅在 macOS 跑（`ci.yml`），Windows/Linux 需新增 runner 与 `#[cfg]` 编译门；`src-tauri/Cargo.toml` 已声明 windows/linux 相关依赖但未见 CI 覆盖 [SOURCE_VERIFIED .github/workflows/ci.yml]
  - 注意 `src-tauri/binaries/` 目前只有 `aarch64-apple-darwin` 的 serve 二进制；Windows/Linux 打包需补预构建二进制或改 `externalBin` 策略 [SOURCE_VERIFIED ls src-tauri/binaries]

---

## 4. Desktop 设计体系盘点（供 Cleanup Center UI 复用）

### 4.1 导航层级

- 一级 Sidebar（`PRIMARY_NAV` 7 项 + 工具区 clients + 底部 gateway 菜单 + settings）；二级：顶部 `TopBar` 面包屑/页内 nav；三级：`Extensions` 页签 / `SettingsHome` 竖排子导航 / `NetworkCenter` 顶部两组导航 + 子页条 [SOURCE_VERIFIED src/app/routes.ts:22-60 src/pages/SettingsHome.tsx src/pages/network/NetworkCenter.tsx:36-190]
- 清理中心接入建议（`[INFERRED]`）：把入口加到 `PRIMARY_NAV` 或 `SETTING_SECTIONS` 之外的一级项（如 `/cleanup`，lucide 图标例如 `BrushCleaning`/`HardDrive`）；`CommandPalette` 自动/手动加关键词（`SECTION_KEYWORDS`）；`TopBar` 标题加 case；`AppShell` 的 `section` 已按 `pathname.split('/')[1]` 作 ErrorBoundary key，无需改。

### 4.2 页面结构 / 布局

- 标准页：`flex min-h-0 flex-1 flex-col` → 可选 `segments` 顶部导航 → 内容（居中 `max-w-[880px]/[1056px]/[1320px]` + `px-8 py-6`），或列表+详情两栏（列表 flex-1 + `Inspector`）[SOURCE_VERIFIED src/pages/Requests.tsx:153 src/pages/AgentGateway.tsx:47-60 src/pages/network/NetworkCenter.tsx]
- 列表/表格：`request-list` 表格 class、`.desktop-page`/`.desktop-page-header`/`.surface-panel`/`.card`/`.card-hover` CSS；列表行 hover、选中态 `bg-selected`、分隔线 `border-t border-border` [SOURCE_VERIFIED src/index.css:339-400,654-712]
- 表单：`Field`/`SettingRow` + `.form-input`；`Segmented`/`Switch`；设置页 `SettingGroup`+`WithSettings`（`src/pages/settings/parts.tsx`）[SOURCE_VERIFIED]

### 4.3 Token（`src/index.css` 实测）

| 类别 | Token/实际值 | 深色值 | 证据 |
| --- | --- | --- | --- |
| 背景 | `--color-bg #ffffff`、`sidebar #f3f3f2`、`card #ffffff`、`card-secondary #f6f6f6`、`hover #f6f6f6`、`selected #ececec` | `#0f0f11`、`#050506`、`#18181b`、`#17171a`、`#17171a`、`#1f1f23` | `[SOURCE_VERIFIED src/index.css:16-60,85-110]` |
| 边框 | `border #ececec`、`border-strong #dddddd` | `#1f1f23`、`#2d2d32` | 同上 |
| 文字 | `text-primary #171717`、`secondary #5c5c5c`、`muted #6d6d6d` | `#ededed`、`#a3a3a8`、`#898990` | 同上 |
| 强调/状态 | `accent #171717`、`on-accent #ffffff`、`success/warning #b45309/error #c62828` + `-soft` 背景、`gateway #15803d`、`chart-1..3` | `accent #ededed`、`warning #ffb35c`、`error #ff6b6b` 等 | 同上 |
| 字号 | `--text-xs 12/16`、`sm 13/20`、`base 15/24`；body 13px/20px、tabular-nums | — | `[SOURCE_VERIFIED src/index.css:16-80,150-154]` |
| 圆角/阴影 | `radius-md 8px`、`lg 12px`；按钮 7px、弹窗 12px、卡片 12px；`--shadow-hairline/panel/pop` | dark 覆盖 surface-pop 等 | `[SOURCE_VERIFIED src/index.css:16-60,85-115]` |
| 字体 | `Geist`/`Geist Mono`（本地 woff2），回退 PingFang SC/Microsoft YaHei UI/Noto Sans CJK SC/system-ui | — | `[SOURCE_VERIFIED src/index.css:1-14,58-65 src/assets/fonts]` |
| 焦点/动效 | `:focus-visible 2px solid accent`；`prefers-reduced-motion: reduce` 全局 0.01ms；lucide stroke 1.5；自定义滚动条 6px | — | `[SOURCE_VERIFIED src/index.css:142-175,502-509,539-541,894-899]` |
| 间距约定 | 无 spacing token；Tailwind 默认 4px 阶梯（页面 `px-8 py-6`、行 `gap-2/2.5/3`、侧栏 `px-4 py-4`） | — | `[SOURCE_VERIFIED src/index.css + 页面]` |

### 4.4 真实 UI 组件清单（详见 §2.17 表）

已覆盖：Button/IconButton/Segmented/Switch/Tag/Dot/Notice/Field/SettingRow/Dialog/Menu/MenuItem/MenuDivider/Inspector/InspectorSection/Blank/Loading/LoadFailed/useConfirm/UnsavedGuard/Cost/BrandMark/ToolLogo/Toast/ErrorBoundary/CommandPalette/CopyButton/CopyAction/FileButton/MarkdownContent/ShortcutDialog/UpdateChecker；原生控件样式：`.form-input`、checkbox/radio accent-color、`<select>` [SOURCE_VERIFIED src/components/ui/* src/index.css:262-280,546-558]

### 4.5 缺失组件 / 需补充项（Cleanup Center 需要）

| 需要 | 现状 | 建议 |
| --- | --- | --- |
| **Table**（列头排序、多选、行展开、粘性表头、虚拟滚动） | 无通用组件；页面手写 `<table className="request-list">`，网络页用自定义网格行 | 新增 `components/ui/table.tsx`（或先用 `.request-list` 风格），与 `Checkbox`、`Pagination` 配套 |
| **Tree**（目录树/勾选树/展开折叠） | 无（Processes “tree” tab 是缩进行渲染，非组件）[SOURCE_VERIFIED src/pages/network/Processes.tsx] | 新增 `Tree`/`CheckboxTree`（支持三态 checkbox、懒展开、键盘导航） |
| **Progress bar** | 无独立组件；Setup 用 `ol` 步骤指示；Toast 有 2px 进度线 [SOURCE_VERIFIED src/pages/Setup.tsx:105-125 src/components/common/Toast.tsx:145-160] | 新增 `Progress`（确定/不确定、percent、`aria-valuenow`）与 `ProgressSteps` |
| **Drawer / Sheet** | 无（`Dialog` 居中；`Inspector` 是常驻侧栏，窄容器变覆盖） | 需要批量操作摘要/详情抽屉可新增 `Drawer`，或复用 `Dialog`+`Inspector` |
| **Checkbox（组件）** | 原生 `<input type="checkbox">` 11+ 处，无统一包装/无障碍组合 | 新增 `Checkbox`（label/indeterminate/description）与 `CheckboxGroup` |
| **Tabs** | 无组件；页面用 NavLink `segments` 或 `Segmented`；requests 细节用 `role=tabpanel` | 如清理中心多视图可复用 `Segmented`；需要真实 tab 语义再新增 |
| **EmptyState** | 两套：`Blank`（居中标题/描述/actions）与 network `Empty`（虚线框） | 统一用 `Blank`；保持 `Empty` 兼容 |
| **Pagination** | 无组件；Requests 手写页码、Sessions “加载更多” | 新增 `Pagination` 或沿用“加载更多” |
| **虚拟列表** | 无 | 清理结果条目可能上千：先做窗口切片（+100/200 模式，见 §2.24），量大再引虚拟化 |
| **目录选择器** | 无 `tauri-plugin-dialog`；截图/剪贴板各有原生选择器；`FileButton` 是 `<input type=file>` | 新增统一 `pickFolder` 命令（macOS `NSOpenPanel` 已有 `mux_shot_folder` 可参考），或引入 `tauri-plugin-dialog`（需新增 capability） |
| **Tooltip / Popover** | 无（用 `title`、`Menu`） | 按需新增 |
| **StatusPill/徽标** | 有 `Tag` + `Tone` | 直接复用 |
| **BulkActionBar** | 无 | 新增（选中 N 项显示清理按钮/估算释放空间） |
| **风险等级提示** | 有 `Notice`（good/warn/bad tone） | 复用 |

### 4.6 深色模式、i18n、无障碍、窗口尺寸与响应式

- 深色：`data-theme` + CSS 变量自动继承；新增组件只用 token（`bg-card`/`text-text-secondary`/`border-border` 等）即自动支持；`scripts/test-ui-css.mjs` 强制两套 palette 对比度。避免硬编码 hex（除网络/桌宠窗口自有 CSS）[SOURCE_VERIFIED src/lib/theme.ts src/index.css:85-115 scripts/test-ui-css.mjs]
- i18n：所有文案进 `src/lib/i18n/messages/*.ts` 的 `[zh, en]` tuple（类型强制），页面用 `useI18n().t`；错误 code 是英文常量不翻译，UI 按 `code` 决定文案（`err.code` 契约）[SOURCE_VERIFIED src/lib/i18n/define.ts src-tauri/src/errors/codes.rs:1-20]
- 无障碍：`useDialogA11y`（弹窗栈、ESC、Tab 焦点循环、关闭还焦点）；`Dialog` 有 `role=dialog/aria-modal/aria-label` + 自动 focus；`Loading` `role=status aria-busy`；`LoadFailed` `role=alert`；`Switch` `role=switch aria-checked`；`Segmented` `role=group aria-pressed`；Toast `aria-live`；focus-visible 2px；对比度测试 [SOURCE_VERIFIED src/lib/useDialogA11y.ts:12-75 src/components/ui/*]
- 窗口尺寸：默认 1280×800，**最小 960×600**；`NARROW_QUERY = max-width: 1000px` 侧栏自动收窄到 56px（可手动覆盖/展开）；容器查询：`main` 宽 ≤940px 时 `Inspector` 变覆盖层，≤820/650 有更多响应式规则；Settings 子导航 ≤840px 变横向；`Requests` 使用局部 `@container/list` [SOURCE_VERIFIED src-tauri/tauri.conf.json:17-20 src/store/sidebar.ts:5,39-45 src/index.css:523,867,889 src/pages/SettingsHome.tsx:43 src/pages/Requests.tsx:153]
- 设计注意：最小宽度 960 时内容区约 960-240-16=704px（侧栏展开）或 888px（紧凑）；清理中心的表格/双栏需要在此宽度可用（或走 `Inspector` 覆盖模式）[INFERRED]

---

## 5. 架构图

### 5.1 当前 MuxLayer 架构图

```mermaid
flowchart TB
  subgraph UI["WebView 前端 (React 19 + Vite + Tailwind v4)"]
    Main["主窗口 App / AppShell / 路由 pages/*"]
    Pet["pet 窗口 PetApp"]
    Clip["clipboard 窗口 PanelApp / clipboard-settings 设置"]
  end

  subgraph IPC["IPC 边界"]
    CMD["tauri-specta：332 个唯一 #[tauri::command]，bindings.ts 生成"]
    EVT["15 个事件 + network://deeplink"]
  end

  subgraph HOST["Tauri Host 进程 (src-tauri, feature desktop)"]
    CMDMOD["app/commands/* (薄封装: 参数校验 + run_blocking)"]
    STATE["AppState { DbPool, gateway_runtime, WakeManager, pet_click_through }"]
    NWM["NetworkManager (Mutex<Option<Arc<NetworkService>>>)"]
    AGM["app/agent_gateway.rs + gateway_manager.rs"]
    MODGW["Model Gateway (in-process axum + SSE/转换/failover)"]
    SH["session_host (每30s 扫描) + session_sync (每1h)"]
    TOOLS["tools/* (9 客户端配置/MCP 客户端配置/skills/instructions)"]
    CLIP["clipboard (800ms 轮询 + 音频/面板窗口)"]
    SHOT["screenshot + shortcuts + wake + tray + cc_notify"]
    SEC["security (local_token / redaction / cli_exposure)"]
    DIAG["diagnostics (checks/report/health_probe/cost_alert)"]
  end

  subgraph DATA["本地存储"]
    MAINDDB[("agentgate.db (SQLite, schema v12, 23 表, 0600)")]
    TOK["~/.muxlayer/token, sessions.db, *_official/, bin/agentgate-serve"]
    CLIPDB[("app_data_dir/clipboard/history-v2.sqlite3")]
    NWST["app_data_dir/network/profiles.json + Keychain secrets"]
    FILES["~/.claude, ~/.codex, ~/.leveler, 客户端配置"]
  end

  subgraph PROC["独立进程 / Helper"]
    SERVE["agentgate-serve (cli feature): serve | agent-service | mcp-agent"]
    TUN["muxlayer-native-tun / meshvia-utun-helper (macOS)"]
    EXT["System Extensions: transparent-extension / packet-tunnel-extension"]
  end

  subgraph CRATE["根 workspace: crates/muxlayer-network"]
    NET["NetworkService: profile 编译/路由/观测/DNS/代理/系统代理/TUN/订阅"]
  end

  subgraph UP["上游/外部"]
    LLM["LLM Providers (OpenAI/Anthropic/...)"]
    CLIENTS["Claude Code / Codex / CodeLeveler / 其他客户端"]
    SYS["macOS 系统: NSPasteboard/ScreenCaptureKit/NetworkExtension/Keychain"]
  end

  Main --> CMD
  Pet --> EVT
  Clip --> CMD
  Main --> EVT
  CMD --> CMDMOD
  CMDMOD --> STATE
  CMDMOD --> NWM
  CMDMOD --> AGM
  CMDMOD --> TOOLS
  CMDMOD --> SH
  CMDMOD --> DIAG
  CMDMOD --> SHOT
  MODGW --> LLM
  CLIENTS --> MODGW
  CLIENTS --> SH
  TOOLS --> FILES
  SH --> FILES
  SH --> MAINDDB
  SH --> SH
  STATE --> MAINDDB
  TOOLS --> MAINDDB
  SEC --> TOK
  CLIP --> CLIPDB
  NWM --> NET
  NET --> NWST
  NET --> TUN
  NET --> EXT
  NET --> SYS
  AGM --> SERVE
  SERVE --> MAINDDB
  SERVE --> PROC
  SHOT --> SYS
  CLIP --> SYS
  DIAG --> EVT
```

### 5.2 现有模块复用关系图（清理中心视角）

```mermaid
flowchart LR
  subgraph NEW["Cleanup Center (待新增)"]
    CCUI["cleanup 页面 (React) /components"]
    CCMD["app/commands/cleanup.rs"]
    CCORE["cleanup::core 扫描/规则/安全策略/作业"]
    CPLAT["cleanup::platform (trash/volume/cfg)"]
    CCJOB["CleanupManager (job + CancellationToken + progress)"]
  end

  subgraph REUSE["直接复用 (成熟/可用)"]
    RUI["AppShell/Sidebar/TopBar/路由/SettingsHome/CommandPalette"]
    RUIC["Button/Dialog/useConfirm/Inspector/Blank/Loading/LoadFailed/Toast/Notice/Tag/Segmented/Switch"]
    RAPI["api.ts unwrap + AppError + Toast 错误"]
    REV["events.rs + collect_events + 200ms 节流模式"]
    RDB["AppState.db (DbPool) + storage::db + migrations v12 + app_settings"]
    RRT["runtime::spawn / db_blocking / commands::run_blocking"]
    RFS["fsutil: home_dir / atomic_write / lock_client_configs"]
    RAH["storage::apply_history 快照/回滚范式"]
    RRQ["storage::request_logs clear/cleanup_older_than (+VACUUM)"]
    RCLIP["clipboard cleanup_preview/confirm token 范式"]
    RTRASH["meshvia-desktop::local_fs::trash (未接线，可参考/移植)"]
    RTEST["vitest+test-utils / Rust 内存 DB+临时 HOME 测试"]
    RI18N["i18n 双语 tuple"]
  end

  subgraph NEWBASE["必须新建底座"]
    NJOB["cleanup_jobs 表 + 作业状态机 + 审计/撤销记录"]
    NCAN["CancellationToken/JoinHandle 作业管理器 + 并发上限"]
    NPROG["CleanupProgress 事件 + 节流"]
    NWALK["递归扫描器 (symlink/权限/取消/并行)"]
    NSIZE["目录大小累计 / 磁盘卷信息 (statvfs等)"]
    NSAFE["清理根白名单/保护名单/ canonicalize 校验"]
    NTRASH["桌面端废纸篓 (macOS ~/.Trash / Win / Linux) + 永久删除二次确认"]
    NUI["Table/Tree/Progress/Checkbox/Pagination/目录选择器"]
    NSEL["目录选择 (无 tauri-plugin-dialog)"]
  end

  CCUI --> RUI
  CCUI --> RUIC
  CCUI --> RAPI
  CCUI --> RI18N
  CCUI --> NUI
  CCUI --> NSEL
  CCUI -->|listen| REV
  CCMD --> CCORE
  CCMD --> CCJOB
  CCORE --> NWALK
  CCORE --> NSIZE
  CCORE --> NSAFE
  CCORE --> NTRASH
  CCORE --> CPLAT
  CCJOB --> NCAN
  CCJOB --> NPROG
  CCJOB --> NJOB
  CCMD --> RDB
  CCMD --> RRT
  CCMD --> REV
  CCMD --> RRQ
  CCORE --> RFS
  CCORE --> RAH
  CCORE -.->|"参考/移植"| RTRASH
  CCORE -.->|"参考两阶段确认"| RCLIP
  CCJOB --> RRT
  NUI --> RTEST
```

---

## 6. 与常见假设/任务背景不一致的事实与风险

| 假设/说法 | 实际 | 处理/风险 |
| --- | --- | --- |
| 仓库根有 `AGENTS.md`/`CLAUDE.md` 约束 | 均不存在（`find` 无结果） | 遵循用户全局 `~/.claude/CLAUDE.md` + 仓库 `CONTRIBUTING.md`；已在本文如实记录 `[SOURCE_VERIFIED]` |
| 工作区 clean | 实际 7 个文件已修改 + 审计期间 `src-tauri/src/lib.rs` 再改（外部进程） | 未回退/未覆盖；文档行号以当前磁盘为准；最终交付前需再采样 `git status` `[SOURCE_VERIFIED]` |
| 「仓库里有 walkdir/notify 等清理常用依赖」 | `agentgate` 直接依赖里没有；`Cargo.lock` 里的 `walkdir` 是传递依赖，`dunce/fs_extra/nix` 在根 workspace lock 中（属于 meshvia 等），不等于桌面可用 | 若需引入须在 `src-tauri/Cargo.toml` 显式加依赖并评估 `deny.toml`/体积/feature gate `[SOURCE_VERIFIED src-tauri/Cargo.lock:69-130 Cargo.lock:810,1004,2221,3989]` |
| 「根 workspace `unsafe_code="forbid"` 约束桌面代码」 | 不成立：`src-tauri` 被 exclude，无该 lint 且实际使用 unsafe（objc2） | 根 crate 方案需遵守 forbid；src-tauri 模块可直接使用 objc2/libc `[SOURCE_VERIFIED Cargo.toml:32,94 src-tauri/Cargo.toml:160 src-tauri/src/clipboard/window/macos.rs:32-47]` |
| 「`tools/mcp*.rs` 是客户端 MCP 配置，不是服务端」（任务背景的判断） | 一半对：`tools/mcp*.rs` 确实是客户端配置；但 `agent_gateway/mcp.rs` **是** stdio MCP Server（headless `mcp-agent`），桌面把 `muxlayer` 条目写进客户端配置让它拉起 | 不要把 `agent_gateway/mcp.rs` 当客户端配置忽略；它属于 Agent Gateway CLI，不在桌面进程内 `[SOURCE_VERIFIED src-tauri/src/agent_gateway/mcp.rs:1-4 src-tauri/src/cli/serve.rs:568-581 src-tauri/src/app/agent_gateway.rs:24,1300-1316]` |
| 「桌面端已有 Trash/回收站实现」 | 仅 workspace crate 有 `local_fs::trash` 且无调用；src-tauri 全部 `remove_file/remove_dir_all` 永久删除 | 清理中心必须新建桌面废纸篓与安全层 `[SOURCE_VERIFIED crates/meshvia-desktop/src/local_fs.rs:122-150]` |
| 「`config_backups` 表用于配置备份」 | 表存在但当前无任何写路径；真正备份是 `client_apply_history` 快照 + 各客户端 `*_official/` + JSON 导出 | 新增备份/清理审计不要指望该表，需建新表或复用 `client_apply_history` 思路 `[SOURCE_VERIFIED src-tauri/src/storage/migrations.rs:952 src-tauri/src/storage/config_backups.rs:1-24]` |
| 「桌面数据都在 app_data_dir」 | token/`sessions.db`/官方配置备份/托管 CLI 在 `~/.muxlayer`；主库/剪贴板/网络/截屏在 app_data_dir；Network 密钥在 Keychain | 清理「应用数据」需覆盖两处 + Keychain + 备份文件，避免只清一半 `[SOURCE_VERIFIED local_token.rs:19-33, session_store.rs:72, save_dir 定义]` |
| 「Network Center 模块可模仿其启动方式」 | `NetworkService` 在 setup 即启动常驻后台观测（2s/1s 循环）；清理中心照抄会白耗资源 | 清理中心必须惰性启动、无启动后台任务 `[SOURCE_VERIFIED src-tauri/src/lib.rs:870-886 crates/muxlayer-network/src/service.rs:1224-1340]` |
| 「已有磁盘容量/大目录遍历/文件监听等通用基础」 | 全部不存在 | 列入必须新建底座（§3.3） |
| `CURRENT_SCHEMA_VERSION` 固定 | 当前 12，但纯新增表/列不 bump（幂等 ensure_additive_*）；新 cleanup 表可走 additive 或 bump 13 并写版本迁移（`agent_gateway/store.rs` 注释曾声称 v13，与实际 12 不一致） | 加表需遵守迁移约定与 `run_migrations` 自检；`migrations` 有测试锁定版本漂移 `[SOURCE_VERIFIED src-tauri/src/storage/migrations.rs:11-70,115 src-tauri/src/agent_gateway/store.rs:1-8]` |
| 前端可用 `@tauri-apps/plugin-dialog` 选目录 | 未安装该插件（package.json/Cargo.toml/capabilities 均无） | 新增目录选择能力（插件或自写命令）`[SOURCE_VERIFIED package.json src-tauri/Cargo.toml src-tauri/capabilities]` |
| 无权限提示即可静默跳过 | 现有 `session_host` 明确区分 `permission_denied` / `unreadable` / `absent` 并在 UI 显示 `source_errors`（`scan.rs:72-85,190-220`） | 清理中心沿用「错误可见、不静默吞」原则 `[SOURCE_VERIFIED src-tauri/src/session_host/scan.rs:54-165]` |