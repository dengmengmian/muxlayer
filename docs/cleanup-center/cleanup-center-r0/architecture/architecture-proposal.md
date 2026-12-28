# 目标技术架构（Architecture Proposal）

> 依据：`architecture/existing-muxlayer-audit.md`、`architecture/capability-reuse-matrix.md`、`research/comparison-matrix.md`、`validation/feasibility-results.md`。

## 1. 结论先行

1. **清理核心 = 根 Cargo workspace 新增独立 crate `crates/muxlayer-cleanup`**（`publish = false`、`license = "UNLICENSED"`、继承 workspace `unsafe_code = "forbid"`），纯业务/算法/数据模型，不依赖 Tauri，可用临时目录做单元与集成测试。
2. **桌面接入 = `src-tauri/src/cleanup/` 适配层**：`CleanupManager`（惰性、`Arc`，挂在 Tauri managed state，不新增常驻线程）、Tauri 命令/事件、`PlatformOps` 的 macOS 实现、SQLite 读写与历史/隔离 journal。`src-tauri` 通过 path 依赖 `../crates/muxlayer-cleanup` 与 `muxlayer-network` 同级。
3. **前端 = `src/pages/cleanup/*`**，在 `PRIMARY_NAV` 增加一级入口「清理」（`/cleanup`），内部沿用 NetworkCenter 的顶部分组 tab 模式（概览/开发清理/应用/磁盘空间 + 历史/隔离区/设置）。
4. **不新增**：独立进程、常驻 daemon、特权 Helper、新数据库、管理员权限、默认完全磁盘访问权限、后台文件监听。全部逻辑在 MuxLayer 进程内按需运行；离开清理页面/应用退出即取消任务、释放资源。
5. **与现有模块零耦合**：不修改 Model Gateway / Network Gateway / Agent Gateway 的业务逻辑；清理 crate 不依赖 `muxlayer-network` 或 `meshvia-*`；Agent 活动证据通过适配层读取 `session_host` 的现有只读注册表（R2，可选），不让清理核心反向依赖。
6. **跨平台**：核心（扫描器、规则引擎、计划/执行状态机、统计、数据模型、进度/取消）跨平台；macOS 差异（应用发现/卸载、废纸篓、权限、clone id、卷信息）走 `PlatformOps` trait；R1 仅实现并验证 macOS；Windows/Linux 仅保留 trait 与模块边界，不声称可用。

## 2. 当前 MuxLayer 架构（基线）

```mermaid
flowchart LR
  subgraph FE["前端 React 19 / Vite / Tailwind v4"]
    Pages["pages/* (Lines/Providers/Requests/Sessions/Agents/Extensions/Network/Settings)"]
    UI["components/ui + layout (Button/Segmented/Tag/Notice/Dialog/Inspector/Toast)"]
    Bind["lib/bindings.ts (tauri-specta 生成)"]
  end
  subgraph TAURI["src-tauri (package agentgate, agentgate_lib)"]
    Cmd["app/commands/* (332 个 #[tauri::command])"]
    State["app/state.rs AppState { db, gateway_runtime, wake, pet_click_through }"]
    Store["storage/* (SQLite + r2d2, schema v12, 23 表)"]
    NetCmd["app/commands/network.rs + NetworkManager"]
    AgentSvc["agent_gateway/* + session_host/* (Claude/Codex/CodeLeveler 扫描)"]
    Tools["tools/* (写客户端配置/备份) · fsutil · security · diagnostics"]
  end
  subgraph WS["根 Cargo workspace (MeshVia 迁移组件, unsafe_code=forbid)"]
    Net["crates/muxlayer-network → meshvia-*"]
    Tun["crates/muxlayer-native-tun + native/*"]
    Svc["services/{controller,relay,edge}"]
  end
  Pages --> UI
  Pages --> Bind --> Cmd
  Cmd --> State --> Store
  Cmd --> AgentSvc
  Cmd --> Tools
  NetCmd --> Net
  Net --> WS
```

事实要点（详见 `existing-muxlayer-audit.md`）：`src-tauri` 被根 workspace exclude、自带 Cargo.lock 与 lints（可用 `objc2`/`libc` unsafe，已有先例）；主库 `agentgate.db`（Tauri app_data_dir），另有 `~/.muxlayer` 数据目录；命令返回 `Result<T, AppError>`（174 错误码）；事件 15 个、有 200ms 合并范式；`runtime::{spawn,db_blocking}` 与 `commands::run_blocking` 提供阻塞池；无通用 job 注册表/进度事件/目录选择器；无 `walkdir/jwalk/ignore/notify/sysinfo/trash` 直接依赖（`walkdir 2.5.0`、`rustix 1.1.6`、`plist 1.10.5`、`blake3 1.8.9` 已在 `src-tauri/Cargo.lock` 传递存在）。

## 3. 目标架构

```mermaid
flowchart TB
  subgraph UI["前端 src/pages/cleanup/*"]
    Home["概览/智能清理"]
    Dev["开发清理 (项目/Rust/Worktree/Agent)"]
    Apps["应用卸载"]
    Disk["磁盘空间 (分析/大文件/重复文件)"]
    HistQ["历史/隔离区/设置"]
  end
  subgraph Adapter["src-tauri/src/cleanup/ (适配层)"]
    Cmd["cleanup commands + events (tauri-specta)"]
    Mgr["CleanupManager (lazy, single-flight scan, plan store, cancel flags)"]
    Plat["MacPlatform: PlatformOps (app/running/trash/volume/clone_id/getattrlist)"]
    Repo["CleanupStore (SQLite: history/quarantine/protections/settings)"]
    AgentBridge["AgentActivitySource (只读 session_host, R2 可选)"]
  end
  subgraph Core["crates/muxlayer-cleanup (纯 Rust, 无 Tauri)"]
    Scan["scanner: Walk + Collectors + Errors + Cancel"]
    Det["detectors: cargo / worktree / app / ecosystem / leftovers"]
    Rules["rules: 内嵌 TOML + RuleEngine + ProtectionPolicy"]
    Acct["accounting: 口径 1-7"]
    Plan["planner + revalidate + executor state machine"]
    Quar["quarantine model + restore"]
    Types["types: ScanResult/CleanupItem/CleanupPlan/Outcome"]
  end
  subgraph Reuse["现有 MuxLayer 基础设施（直接复用）"]
    DB["storage/db.rs · migrations · app_settings"]
    Err["errors::AppError + codes"]
    RT["runtime::spawn/db_blocking · run_blocking"]
    FS["fsutil: home_dir/atomic_write"]
    Ev["events 广播 + 节流范式"]
  end
  UI --> Cmd --> Mgr
  Mgr --> Core
  Mgr --> Plat
  Mgr --> Repo --> DB
  Mgr --> RT
  Cmd --> Err
  AgentBridge -.-> Mgr
```

### 3.1 逻辑职责如何落到实际模块（避免 17 个 crate）

| R0 规格中的逻辑职责 | 落点 | 说明 |
| --- | --- | --- |
| Scan Coordinator | `core::scan::ScanSession` + `src-tauri::cleanup::CleanupManager` | 核心负责遍历/收集/取消；适配层负责单飞、事件节流、命令入口 |
| File System Scanner | `core::scan::walk`（walkdir + errors + cancel） | `scanner-design.md` |
| Disk Usage Analyzer | `core::collectors::AggregateCollector`（R5 完善 UI） | 与扫描器同一遍历 |
| Project Discovery | `core::detectors::projects`（R2） | 数据驱动标记表 + manifest 上下文 |
| Application Discovery / Ownership Resolver | `core::detectors::app` + `PlatformOps`（macOS） | `product/application-uninstaller.md`、`security/application-ownership.md` |
| Developer Artifact Detector | `core::detectors::{cargo, ecosystem}` | `product/developer-cleanup.md` |
| Git Worktree Analyzer | `core::detectors::worktree` | 通过注入的 `GitRunner`（子进程 `git`，只读查询）实现 |
| Rule Engine / Risk Assessment / Protection Policy | `core::rules` + `core::policy` | `rule-engine.md`、`security/protection-policy.md` |
| Cleanup Planner / Executor | `core::plan`（含 revalidate、fd 安全执行） | `cleanup-execution.md` |
| Quarantine / Recovery | `core::quarantine` + `CleanupStore`（journal in SQLite） | `recovery-design.md` |
| Operation History | `CleanupStore`（复用 SQLite） | 只存摘要/结果，不存文件清单内容 |
| Platform Adapter | `core::platform::PlatformOps` trait + `src-tauri/src/cleanup/platform_macos.rs` | `platform-abstraction.md`、`macos-integration.md` |
| Desktop Integration | `src-tauri/src/cleanup/{commands,events,manager}.rs` + `src/pages/cleanup/*` | 复用 AppState/DB/错误/事件/UI 组件 |

**为什么核心放独立 crate 而不是 `src-tauri` 内模块**：根 workspace 的 `unsafe_code = "forbid"` 强制核心不碰 FFI；独立的 `cargo test` 可在无 Tauri/WebKit 环境下跑临时目录集成测试（快、稳定）；后续 Windows/Linux 桌面壳或其他 CLI 可复用。**为什么不拆成多 crate**：R1 的核心逻辑内聚（~3–5k 行），拆多个 crate 只增版本/编译/依赖管理成本；单 crate 内按模块分层即可。

**为什么平台实现放 `src-tauri`**：macOS 平台能力需要 `objc2`/`libc`/`unsafe`（NSWorkspace/trashItem/getattrlist），`src-tauri` 已有这些依赖与 unsafe 先例（clipboard/window/macos.rs），根 workspace crate 禁止 unsafe；同时平台实现需要访问 `session_host`（R2）与 Tauri app_data_dir。核心只依赖 `PlatformOps` trait，测试用 fake。

## 4. 关键数据流

### 4.1 扫描数据流

```mermaid
sequenceDiagram
  participant U as 用户
  participant FE as Desktop UI
  participant M as CleanupManager(tauri)
  participant S as ScanSession(core)
  participant P as PlatformOps
  participant DB as SQLite
  U->>FE: 开始扫描
  FE->>M: cleanup_scan_start(request)
  M->>M: 单飞检查 / 合并根 / bump generation
  M->>S: spawn_blocking(scan)
  loop 节流 100ms
    S-->>M: progress {entries, phase, errors}
    M-->>FE: event cleanup://scan-progress
  end
  S->>S: walkdir(不跟随 symlink) + collectors fan-out
  S->>P: 运行状态/构建锁/卷信息(按需)
  S-->>M: ScanResult {groups, aggregates, errors, incomplete}
  M->>DB: 写 scan_history 摘要(可选)
  M-->>FE: event cleanup://scan-done(scan_id)
  FE->>M: cleanup_scan_items(scan_id, filter, cursor, limit)
  M-->>FE: 分页条目(≤200/页)
```

### 4.2 清理计划生命周期

```mermaid
flowchart LR
  A["Review 勾选"] --> B["cleanup_plan_create"]
  B --> C["CleanupPlan (内存, 10min TTL)"]
  C --> D["Confirm dialog"] --> E["cleanup_plan_execute(plan_id, confirm_token)"]
  E --> F["Revalidate 每项 (身份/保护/锁/Git/运行)"]
  F -->|失败| G["Skipped / Blocked 原因"]
  F -->|通过| H["Execute (fd 相对删除 / 隔离 rename / git worktree remove)"]
  H --> I["Verify + Report (items + volume delta)"]
  I --> J["SQLite cleanup_history + cleanup_quarantine"]
  C -.过期/代次变化/重启.-> K["PLAN_EXPIRED"]
```

### 4.3 文件归属判断（应用）

```mermaid
flowchart TB
  A["候选路径"] --> B{"是否系统/保护目录?"}
  B -- 是 --> X["F 类: 永不删除"]
  B -- 否 --> C{"用户保护/排除?"}
  C -- 是 --> X
  C -- 否 --> D{"证据等级?"}
  D -- "L1 精确: Bundle ID 约定目录 / 容器 MCMMetadataIdentifier / App Group entitlement 且无其他应用引用 / LaunchAgent Program 指向 Bundle / pkg 收据" --> E["默认可选 (缓存/日志 A; 偏好/Support D 需逐项)"]
  D -- "L2 强: LaunchAgent Label / 辅助组件路径" --> F2["仅展示, 需逐项确认"]
  D -- "L3 启发式: 名称相似/公司名/TeamID 推断" --> G["仅展示, 默认不选, 逐项确认; 永不批量"]
  D -- "共享: Group Container 被其他已安装应用引用" --> H["禁止删除"]
  D -- 证据缺失 --> G
```

### 4.4 清理执行状态

见 `architecture/cleanup-execution.md` §4/§8（计划级/条目级状态机），本文不重复。

### 4.5 macOS 权限边界

```mermaid
flowchart LR
  subgraph Normal["普通用户权限 (R1 全部能力)"]
    A["~/Library/Caches, Logs, Application Support (非 TCC 保护)"]
    B["/Applications, ~/Applications (用户安装)"]
    C["用户配置的开发根目录 (Cargo/Node/...)"]
    D["Git 工作树与仓库 (只读查询 + git worktree remove)"]
    E["MuxLayer 隔离区 (~/Library/Application Support/com.mengmian.agentgate/cleanup)"]
  end
  subgraph TCC["TCC 保护 (默认跳过并标注 / 用户可手动授权 FDA)"]
    F["~/Library/Safari, Mail, Messages, 部分 Containers"]
    G["~/Desktop, ~/Documents, ~/Downloads (首次访问可能触发系统授权)"]
  end
  subgraph Forbidden["R1 禁止自动操作"]
    H["/Library/LaunchDaemons, /Library/PrivilegedHelperTools, 系统目录"]
    I["需要 root / admin 的任何写操作"]
  end
  Normal --> OK["可扫描/可清理 (计划 + 二次复核 + 保护)"]
  TCC --> SKIP["incomplete=true + 权限不足 UI / 引导设置"]
  Forbidden --> GUIDE["只读展示 / 官方卸载器引导 / AdminRequired 跳过"]
```

## 5. 复用的现有能力与必须新建的底座

| 类别 | 直接复用 | 补充/新建 |
| --- | --- | --- |
| 存储 | `storage/db.rs` 连接池/WAL/`begin_write`、`storage/migrations.rs`（v12；用 `ensure_additive_tables` 加表）、`storage/app_settings.rs` 范式 | 新表 `cleanup_history` / `cleanup_history_items` / `cleanup_quarantine` / `cleanup_protections` / `cleanup_settings`（见 `data-model.md`）；不建新库 |
| 任务与并发 | `runtime::db_blocking`、`commands::run_blocking`（spawn_blocking） | `CleanupManager` 单飞扫描、取消标志、计划存储、进度节流发送（复用现有 200ms 合并范式，节流 100ms） |
| IPC | tauri-specta `collect_commands!`/`collect_events!`、`AppError`+codes、`src/lib/bindings.ts` 自动生成 | 清理命令/事件/错误码常量（`api-and-event-contracts.md`） |
| 文件系统 | `fsutil::home_dir`、`atomic_write`（写配置/保护规则）、`fs::canonicalize` 用法 | `muxlayer-cleanup` 扫描器/规则/执行器（fd 相对删除用 `rustix`）；macOS 平台适配（app/trash/volume/clone-id） |
| 进程/应用信息 | `tools/process_detect.rs`、`muxlayer-network` 的进程采样（不直接耦合）、`session_host`（Claude/Codex/CodeLeveler 只读状态） | macOS `lsappinfo`/NSRunningApplication 运行状态；AgentActivitySource 适配（R2） |
| 前端 | `components/ui/*`（Button/IconButton/Segmented/Switch/Tag/Dot/Notice/Field/SettingRow/Dialog/Menu/Inspector/InspectorSection/Blank/Loading/LoadFailed/Toast/confirm）、`components/layout/*`、`src/lib/i18n`、`usePolling/useResource/useDialogA11y`、大数据分页经验 | 新 UI：`Checkbox`、`Table`（紧凑表格封装）、`Tree/CheckboxTree`、`Progress`、`EmptyState`（Blank 已可复用）、`Drawer`（Inspector 复用）、虚拟化/分页列表组件、清理专属 i18n 命名空间 `cleanup.*` |
| 目录选择 | 无（无 `tauri-plugin-dialog`） | 自研 `pickFolder` 命令（macOS 用 `NSOpenPanel` via objc2）或后续评估引入 dialog 插件 + capability；R1 选择「自研最小 NSOpenPanel 封装」避免新增插件权限面 |
| 通知 | `tauri-plugin-notification`（已有可选依赖） | 隔离区到期提醒（R3，默认关闭） |
| 权限 | Tauri capabilities（主窗口 `default`）、hardened runtime 打包脚本 | 不新增 entitlement；不改 Info.plist usage description（除非后续需要 FDA 引导文案，不需要） |

## 6. 规格第八节 12 问的逐项回答

| # | 问题 | 回答 |
| --- | --- | --- |
| 1 | 清理核心放在哪里最合理？ | `crates/muxlayer-cleanup`（纯 Rust，可测）+ `src-tauri/src/cleanup/` 适配层（见 §3） |
| 2 | 是否可以复用现有 Runtime？ | 是：`runtime::db_blocking`/`run_blocking`/`spawn_blocking`；不新建线程池或常驻任务 |
| 3 | 是否可以复用现有任务机制？ | 部分：有阻塞池，但**无通用 job/取消/进度**；新增轻量 `CleanupManager`（单飞 + 原子取消标志 + 节流事件），不抽象成通用 job 框架（简单优先） |
| 4 | 是否可以复用现有数据库？ | 是：同一 `agentgate.db`，新增 5 张表（additive migration）；历史/隔离 journal 事务复用 `begin_write` |
| 5 | 是否可以复用现有系统能力？ | 复用 `fsutil::home_dir`、`session_host` 只读状态（R2）、`tools::process_detect`（参考/可用）、macOS `objc2` 依赖与打包签名链路；不依赖网络中心的 `muxlayer-network` |
| 6 | 是否可以复用 Agent Gateway 的项目与进程信息？ | 仅复用 `session_host` 对 Claude/Codex/CodeLeveler 的**只读**会话/项目状态（R2 的 AgentActivitySource），不修改 Agent Gateway 任何业务逻辑；外部 Agent（Cursor 等）无法观察 → 标「未知」 |
| 7 | 是否需要独立 Helper？ | **否**（R1–R6 当前设计均不需要）；所有操作在普通用户权限完成；admin 项标记并跳过/引导官方卸载器 |
| 8 | 是否需要独立常驻服务？ | **否**；无 daemon/守护进程/文件监听；页面关闭即取消任务 |
| 9 | 如何避免清理功能阻塞 Desktop？ | 所有 I/O 在 `spawn_blocking`；扫描/删除协作取消（每 256 项检查）；事件节流；IPC 只传摘要与分页；`CleanupManager` 单飞避免并发打满磁盘；不占用 Tauri 主线程 |
| 10 | 如何保持其他模块不受影响？ | 新 crate 不被任何现有 crate 依赖；`src-tauri` 仅新增 commands/events + 一个 AppState 外层的 managed state；不修改现有 commands/表/事件语义；前端新增懒加载路由 `/cleanup`；现有导航仅加一项 |
| 11 | 清理功能关闭后是否可以完全释放资源？ | 是：无后台线程/daemon/监听；离开 `/cleanup` 路由时前端调用 `cleanup_cancel`；任务结束即释放；`CleanupManager` 仅在首次命令时惰性初始化（内存占用为计划/结果缓存，≤ 数十 MB） |
| 12 | 未来 Windows/Linux 扩展空间？ | 核心跨平台；平台差异全部经 `PlatformOps` trait；执行器 Unix 实现（macOS/Linux 共用 rustix 路径）、Windows 需独立实现（`std`/`windows-sys`）并在 R6+ 单独验证；R1 不声称 Windows/Linux 可用 |

## 7. 与现有模块的边界约束（工程红线）

1. 不修改 `src-tauri/Cargo.toml` 中现有 feature 语义；`muxlayer-cleanup` 作为普通依赖加入（始终编译；无 feature 开关也可以，体积/二进制影响小 — 若需减包可后续加 `cleanup` feature，但 desktop 默认开启）。
2. 不修改 `Cargo.toml`（根 workspace）现有 members 的依赖方向：只新增一个 member `crates/muxlayer-cleanup`，不被其他 crate 依赖（仅 `src-tauri` 引用）。
3. 不修改数据库已有表/迁移步骤；只追加新表（`ensure_additive_tables`）并保持 `CURRENT_SCHEMA_VERSION` 不变（遵循 `storage/migrations.rs` 注释对旧版本降级兼容的约定）——新表通过 `CREATE TABLE IF NOT EXISTS` 幂等创建；若未来需要改列，再评估版本 bump。
4. 不新建公共「任务框架」「规则框架」供其他模块使用；清理中心内部实现保持私有、可替换。
5. 不修改 `Info.plist`、`tauri.conf.json` 的窗口/安全配置（否则影响打包/更新链路）；如需新 capability 权限，只增加 `cleanup` 相关的最小集合（R1 不需要任何新的插件权限）。
6. 规则下发的数据全部编译进二进制；不在运行时联网拉规则；不向任何外部服务发送扫描结果。

## 8. 资源与性能初值（未测项标目标）

- 扫描 10 万小文件：本机暖缓存 ~0.2–0.3s（V5 实测）；R1 目标在 1M 文件、冷缓存下 P95 ≤ 10s（**目标值，未测**），且首条进度结果 ≤ 500ms（**目标值**）。
- 内存：扫描流式聚合，不保存全量条目；候选集有上限（大文件 TopN 2000、重复候选 ≤ 50 万路径）；目标峰值 RSS（桌面进程整体）清理期间增量 ≤ 150MB（**目标值**）。
- 事件频率：≤ 10 次/秒（100ms 节流）；单条事件 < 2KB。

## R0.1 架构修订（权威）

- **决策落盘**：D1 独立一级入口；D2 R1 扩展为多开发根/多项目/批量/Rust 完整识别+增量清理/Worktree 只读+构建产物清理；D3 A 类确认后直接删除；D4 Agent 数据永久保护；D5 启动项 R6；D6 无 MCP；D7 最小权限；D8 新 crate `publish=false` + `license="UNLICENSED"`（不继承 MIT，不改根/MeshVia）；D9 深度卸载默认保护个人数据；D10 只暴露已实现能力（R1 原型隐藏未实现入口）；D11 平台最小 FFI 政策；D12 大文件/Downloads 保守。详见 `docs/dev/cleanup-center-r0-1/decisions.md`。
- **R1 接入方式**：独立 crate `crates/muxlayer-cleanup`（纯 Rust、`unsafe_code="forbid"`、私有授权）+ `src-tauri/src/cleanup/*` 适配 + `src/pages/cleanup/*`；不新增常驻进程/数据库/Helper/root/FDA；复用现有 SQLite（additive 表）、任务/事件/命令规范、设计 token。核心模块职责保持内聚，不拆 17 个 crate；不引入新框架/UI 库。
- **R1 能力边界**：仅 Rust incremental 直接删除 + Worktree 只读（含构建产物清理）；无隔离区 UI/恢复、无智能清理/应用卸载/全盘磁盘 UI。隔离/恢复设计保留给后续阶段（D3：不要求可再生产物先移入隔离区）。
- **R1 契约/数据**：计划快照不可变；执行前复核只跳过/缩小；`Outcome` 状态集合扩展（Pending/Running/Completed/PartiallyCompleted/Skipped/Blocked/Failed/Cancelled/RecoveryRequired 预留）；Rust 锁/目录身份/证据等级入模型；见 `architecture/cleanup-execution.md`、`architecture/data-model.md`、`architecture/api-and-event-contracts.md`、`product/rust-cleanup.md` §4。
- **文档权威顺序**：R0.1 决策与修正（`docs/dev/cleanup-center-r0-1/`）> 本目录已修订专项（rust-cleanup/git-worktree-cleanup/smart-cleanup/security） > R0 历史研究/可行性证据（保留可追溯）。
