# 第三方依赖评估（Dependency Evaluation）

> 数据来源：`cargo info`（2026-12-28 实时查询）与仓库现有 `src-tauri/Cargo.lock` / 根 `Cargo.lock`；未运行 `cargo add`/构建。原则：优先复用锁文件里已有的传递依赖（不扩大供应链）；不为单个简单能力引入大框架；`cargo deny check`（`deny.toml`）在 R1 门禁执行。

## 1. 决策总表

| 名称 | 用途 | 版本（lock / 最新） | 许可证 | 维护/平台 | 核心依赖/体积影响 | 安全/构建风险 | 替代 | 是否必须引入 | 推荐结论 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| **walkdir** | 递归目录遍历（不跟随 symlink、same_file_system、max_depth、filter_entry、错误逐项） | lock `2.5.0`（根 lock `2.5.1`）/ 最新 `3.1.1` | Unlicense/MIT | BurntSushi；跨平台；稳定 | 仅 `same-file`（+ winapi-util Windows）；已在锁内 → 无新增锁条目 | 纯安全代码；无 CVE 已知（R0 未查 advisory 库，R1 用 cargo-deny/audit 验证） | 自研 std 遍历 / `ignore`（带 gitignore 语义，不适合全盘）/ `jwalk`（并行，未测收益） | 是（直接依赖） | **引入 `walkdir = "2"`**（解析到锁内 2.5.x）；不升级到 3.x（避免新锁条目与未评估变更）。R5 再评估 `jwalk`/`getattrlistbulk` |
| **rustix** | 执行器的 fd 相对安全操作：`openat/readdir/statat/unlinkat/renameat/flock` 的 safe 封装（Unix） | lock `1.1.6` / 最新 `1.1.7` | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | bytecodealliance；Linux/macOS 等 Unix；活跃 | 已在 `src-tauri` 锁内（传递）→ 能直接引入为直接依赖；特性裁剪（`fs`）体积小 | 安全封装；内核 syscall 行为差异需测试；不新增 C 库 | `libc` + unsafe（`src-tauri` 可用但核心 crate `unsafe_code=forbid` 不允许） | 是（核心 crate Unix 实现） | **引入 `rustix = { version = "1", features = ["fs"] }`**（匹配锁 1.1.6）；macOS/Linux 共用；Windows 分支后续单独实现 |
| **plist** | 解析 macOS Info.plist / LaunchAgent plist / 容器 metadata plist（XML+二进制 plist） | lock `1.10.5` / 最新 `1.11.0`（最新 1.10 系列见 cargo info 1.8→1.11） | MIT | ebarnard；纯 Rust；跨平台 | 已在锁内；`quick-xml`、`time` 等传递依赖已在 | 解析不可信 plist 需防膨胀（大小上限/深度限制，R3 加）；无 unsafe | `plutil -p` 子进程（系统命令输出解析脆弱）；CFPropertyList（FFI） | 是（R2/R3 应用证据） | **引入 `plist = "1"`**（锁 1.10.5）；读取时做 ≤ 1MB 大小限制与错误降级（不 panic） |
| **toml** | 解析内嵌规则表 `rules/*.toml`（编译期 `include_str!` → 运行时解析） | lock `1.1.2+spec-1.1.0` / 最新 `1.2.3` | MIT OR Apache-2.0 | toml-rs；活跃 | 已在 `src-tauri` 锁内（传递 1.1.2）；`serde` 已有 | 内嵌可信规则数据，风险低 | `toml_edit`（锁内 0.22.27，已在 src-tauri 依赖声明但代码用哪版本？直接用它也可）；`serde_yaml`（已用但 YAML 更复杂） | 是（规则解析，R1） | **引入 `toml = "1"`**（锁 1.1.2）或复用 `toml_edit`；推荐 `toml`（只读解析 API 简单）。R1 验证锁解析无新增条目 |
| **blake3** | 重复文件内容摘要（R5） | lock `1.8.9` / 最新 1.8.9 | CC0-1.0 OR Apache-2.0 OR Apache-2.0 WITH LLVM-exception | BLAKE3 team；活跃 | 已在锁内；可选 SIMD 特性增加编译复杂度 | 纯 Rust/汇编优化（有 unsafe 内部实现，但属外部 crate）；hash 非加密用途 | `sha2`（已在根 workspace/锁 0.10.9，较慢但足够） | 否（R5 可选） | **R5 再决定**：若引入用 `blake3 = "1"`（锁 1.8.9）；R1–R2 不需要哈希 |
| **sha2** | （备选）重复文件摘要 / 已有用途 | 根 workspace `0.10.9`；src-tauri 锁 0.10.9 | MIT OR Apache-2.0 | RustCrypto | 已在锁内 | — | blake3 | 否（已有） | 不新增（已有依赖，R5 可免新增直接用） |
| **jwalk** | 并行遍历 | 不在锁 / — | — | — | 新增锁条目 + rayon | 未测收益 | walkdir | 否 | **不引入**（R5 仅当基准证明需要） |
| **ignore** | gitignore 过滤 | 不在锁 / — | — | — | 新增 | 对清理/磁盘是错误默认（跳过 ignored） | git 自身 `--ignored` + 只读 | 否 | **不引入**（扫描器不使用；如未来仅用于代码搜索场景另议） |
| **notify** | FSEvents/文件监听 | 不在锁 / — | CC0-1.0 | — | 新增锁条目 | 常驻监听资源/权限 | 按需扫描 | 否 | **不引入**（R1–R2 明确不做；R5 再评估） |
| **sysinfo** | 进程/系统信息 | 不在锁 / — | — | — | 新增 | 权限/平台差异 | 现有 `muxlayer-network` 进程采样/平台 API（lsappinfo/NSWorkspace） | 否 | **不引入**（不重复现有能力；R2 用平台 API） |
| **trash** | 废纸篓跨平台 | 不在锁 / — | — | — | 新增 | macOS 实现依赖 AppleScript/权限 | 平台 API `NSFileManager trashItem`（objc2） | 否 | **不引入**（R2+ 用原生 API） |
| **objc2 / objc2-app-kit / objc2-foundation** | macOS 平台适配（NSWorkspace/NSRunningApplication/NSOpenPanel/NSFileManager） | 已在 `src-tauri`：objc2 0.6、objc2-foundation 0.3.2、objc2-app-kit 0.3 | MIT/Apache-2.0（objc2 家族） | 活跃 | 已在锁；只需在 Cargo.toml 为 macOS target 增加 features（可能 `NSWorkspace`, `NSRunningApplication`, `NSOpenPanel`） | features 具体名编译时确认（UB 风险低但 unsafe FFI 需按现有模式封装） | `lsappinfo`/`open -R` 子进程部分能力 | 部分必须（R1 目录选择/Finder；R2 运行应用） | **复用现有 crate + features**；不新增 crate |
| **tauri-plugin-dialog** | 目录选择 | 未引入 | MIT/Apache | — | 新增插件 + capability 权限面 | 需改 capability/打包 | 自研 `NSOpenPanel` 命令（objc2，已依赖） | 否 | **不引入**（R1 自研最小 NSOpenPanel 封装，缩小权限面与依赖） |
| **rusqlite / r2d2 / tokio / serde / serde_json / specta / tauri-specta / chrono / uuid / tempfile** | DB/异步/IPC/时间/ID/测试 | 已在 `src-tauri` | MIT/Apache 等 | 现有 | 复用 | 无新增 | — | 已有 | **复用，不新增** |
| **fsutil / storage / runtime / errors** | 现有仓库能力 | 现有 | 项目内 | — | 复用 | — | — | — | **复用**（`architecture/capability-reuse-matrix.md`） |

## 2. 依赖决策汇总

- 核心 crate `crates/muxlayer-cleanup` 新增**直接依赖**（R1 实际编译时确认，均已在 `src-tauri/Cargo.lock` 中传递存在，预计不新增锁条目）：
  `serde`、`serde_json`、`toml`（1.1.2）、`walkdir`（2.5.x）、`rustix`（1.1.x, features=["fs"]）、`thiserror`?（检查是否锁内；若未用可手写 error enum 以减少依赖；MuxLayer 现有 `AppError` 风格为自定义 struct → 核心用自定义 `CleanupError` enum，无 anyhow/thiserror 依赖）。
- `src-tauri` 新增：`muxlayer-cleanup = { path = "../crates/muxlayer-cleanup" }`；macOS target 下 `objc2-app-kit` 增加少量 features；可能不需要新 crate（`plist` 由核心 crate 直接依赖，核心负责解析）。
- 不引入：`jwalk`、`ignore`、`notify`、`sysinfo`、`trash`、`tauri-plugin-dialog`、`anyhow`、`thiserror`、`blake3`（R5 前不引入）、`rayon`。
- **体积/构建影响**：walkdir/rustix/plist/toml 都在现有依赖图内 → 最终二进制增量主要来自新增业务代码，预计 < 2MB（目标值，R1 构建后实测）；`rustix` 仅启用 `fs` 特性，避免全量特性膨胀。

## 3. 安全与维护评估

1. `cargo deny check`（仓库根 `deny.toml` 已配置 licenses/ban/yanked 等；`src-tauri` 是 exclude 需单独运行 `cargo deny check --manifest-path src-tauri/Cargo.toml` 或统一在 R1 脚本中检查）→ R1 门禁必须通过；R0 未运行（避免构建/锁变动）。
2. 版本锁定：Cargo.lock 提交（`src-tauri/Cargo.lock` 已受版本控制）；根 workspace 新增 crate 后 `Cargo.lock` 更新（新增 member 无外部新依赖 → lock 变化极小，但仍属 R1 改动，需审查 diff）。
3. 解析不可信输入（plist/toml/rules）的边界：只解析可信内嵌规则 TOML；外部 plist 设大小上限（1MB）/错误降级；不 panic、不 unwrap 在用户输入路径上。
4. 不引入 C 原生依赖（openssl 等）→ 保持现有纯 Rust/系统框架构建链。
5. 供应链风险：四个新直接依赖均为高知名度/活跃/宽松许可；`walkdir` 根 lock 同时存在 2.5.1 与 src-tauri 2.5.0（workspace 与 exclude 锁独立），R1 各锁校验版本一致；`rustix` 后续若自动升级导致新增条目需审查。

## 4. 与现有依赖的边界（不重复引入同类）

| 需求 | 已有能力（复用） | 说明 |
| --- | --- | --- |
| 子进程 | `std::process::Command`（现有代码广泛使用） | 不引入 `duct`/`xshell`；统一封装 `GitRunner`/`CargoRunner` 确保无 shell、超时、环境净化 |
| 时间 | `chrono`（已有） | 仅历史时间戳/展示；扫描计时用 `Instant` |
| 随机 token | `rand` 0.9（已有）/ `getrandom`（根锁） | `confirmToken` 用 `rand::random`/`getrandom` |
| 数据库 | `rusqlite` + `r2d2`（已有） | 新表复用同一连接池 |
| 日志 | `tracing`（已有） | 不打印用户文件清单 |
| 并发/取消 | `tokio`（已有）+ `std::sync::atomic` | 不引入 `rayon` 或 `CancellationToken`（R1 用 AtomicBool；如后续统一用 tokio-util，其已在锁内） |
| 目录选择 | 无 | 自研 NSOpenPanel（R1） |
| 文件哈希 | `sha2`（已有）/ `blake3`（锁内，R5 可选） | 不引入 hashing 框架 |

## R0.1 依赖范围澄清（权威）

- **R1 实际需要**：`walkdir = "2"`（锁内 2.5.x）、`rustix = { version = "1", features = ["fs"] }`（锁内 1.1.x）用于新 crate；`serde/serde_json`、存储/事件/类型生成复用现有；测试 `tempfile`（锁内）。**R1 不需要** `plist`、`toml`、`blake3`、`objc2` 新 features、`tauri-plugin-dialog`、`notify`、`jwalk`、`ignore`、`sysinfo`。
- `plist`（R3 应用证据）、`blake3`（R5 重复文件）仅在对应阶段重新验证锁内条目后引入；`toml` 仅 R4 规则表需要时引入（R1 规则由 Rust 检测器实现）。
- 版本以锁内现有为准；不升级（避免未评估变更）；R1 门禁：`cargo tree --locked` 无新锁条目、`cargo deny check`（如启用）、`cargo clippy -D warnings`。
- D11：R1 不默认引入 FFI；若目录选择必须用 `NSOpenPanel`，复用锁内 objc2-app-kit feature 增量并在 T0 编译验证，unsafe 仅限平台层。
