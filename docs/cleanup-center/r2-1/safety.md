# R2.1-A 全量扫描副作用与工具链保护

## 1. Rustup 事故复盘（基于历史文档 + 本轮复核）

R2 历史记录（`docs/cleanup-center/r2/issue-ledger.md`、`executive-summary.md`）：
1. 扫描前工具链：R2 文档基线为 `rustc/cargo 1.95.0`，`stable-aarch64-apple-darwin` 指向 1.95.0；未保留更多事前目录/时间戳证据。
2. 首次真实扫描：R2 实现通过 rustup proxy 执行 `cargo metadata`，环境未固定 `RUSTUP_TOOLCHAIN`、未禁用自动安装。
3. 触发路径：项目 `rust-toolchain(.toml)` → rustup proxy 读取项目配置 → 选择其他 channel → 发生自动安装（新增 4 个工具链），并导致默认 `stable` 链接/工具链选择异常。
4. 当时保护未生效原因：探针按 PATH 解析 `cargo`（即 rustup proxy），cwd 为项目目录，环境变量未固定 active 工具链且允许自动安装。
5. 恢复：R2 文档记录清理扫描创建的 4 个工具链并恢复 `stable -> 1.95.0`，`cargo --version` 复核 1.95.0。历史未保留创建/删除每个工具链的原始目录清单，因此“完全等于事发前字节状态”无法证明；可证明项：当前 `~/.rustup/toolchains` 为 1.90.0/1.94.0/1.95.0/1.98.0 + `stable -> 1.95.0`，`settings.toml` default=`stable-aarch64-apple-darwin`。
6. R2 修复：固定 active 工具链、`RUSTUP_AUTO_INSTALL=0`、`RUSTUP_NO_UPDATE_CHECK=1`、含工具链配置项目只读。
7. 本轮独立发现：**即使固定 `RUSTUP_TOOLCHAIN`，只要仍通过 rustup proxy 调用，`rustup` 在 `RUSTUP_HOME` 缺少 `settings.toml` 时会写入 `settings.toml`**（隔离实验复现）。因此本轮彻底移除扫描路径上的 rustup proxy。

### 工具链恢复验证（本轮）
- 证据：`docs/dev/cleanup-center-r2-1/evidence/toolchain-before.txt` 与扫描后对比：`settings.toml` mtime/hash 不变（Apr 22 21:26），toolchains 列表不变，`stable` 仍指向 1.95.0。
- 无法证明的边界：缺乏 R2 事发前完整工具链目录内容快照（组件/哈希），只能证明当前状态与 R2 记录/R2.1 基线一致。

## 2. 统一只读探针边界（本轮实现）
- **Cargo**：静态读取 `RUSTUP_HOME/settings.toml` 的 `default_toolchain` 或进程 `RUSTUP_TOOLCHAIN`，解析到 `~/.rustup/toolchains/<tc>` 的真实目录并**直接执行 `<toolchain>/bin/cargo`**，不经过 rustup proxy；`RUSTUP_AUTO_INSTALL=0`、`RUSTUP_NO_UPDATE_CHECK=1`、`CARGO_NET_OFFLINE=true`、`--no-deps --offline`；工具链缺失 fail-closed，不 spawn。项目 `rust-toolchain(.toml)` 仅静态解析（只匹配已安装目录），绝不运行 rustup。
- **Git**：`/usr/bin/git -c core.fsmonitor=false -c core.hooksPath=/dev/null -c core.untrackedCache=false -c gc.auto=0 -c maintenance.auto=false -c core.pager=cat`，环境 `GIT_OPTIONAL_LOCKS=0`、`GIT_TERMINAL_PROMPT=0`、`GIT_ASKPASS=/usr/bin/false`、`GIT_SSH_COMMAND=false`、`GIT_PROTOCOL_FROM_USER=0`；只解析 `.git` 文件取 git dir（无 git 子进程）。不执行 fetch/pull/gc/maintenance/prune。
- **Go**：`GOTOOLCHAIN=local`、`GOTELEMETRY=off`（阻止本地计数文件写入）、cwd=HOME。
- **Node/npm/pnpm/yarn/corepack/uv**：`NO_UPDATE_NOTIFIER=1`、`npm_config_update_notifier=false`、`npm_config_manage_package_manager_versions=false`、`COREPACK_ENABLE_NETWORK=0`、`COREPACK_ENABLE_DOWNLOAD_PROMPT=0`、`COREPACK_ENABLE_AUTO_PIN=0`、`COREPACK_ENABLE_STRICT=0`、`YARN_ENABLE_NETWORK=0`、`YARN_ENABLE_TELEMETRY=0`、`UV_OFFLINE=1`、`npm --version --offline`。
- **Python**：所有 pip 探针使用 `python3 -I -m pip ...`（隔离模式：忽略 PYTHONPATH/user-site/cwd），`PYTHONSAFEPATH=1`、`PIP_DISABLE_PIP_VERSION_CHECK=1`；不执行项目 venv 内解释器。
- **Swift/Xcode**：纯静态路径/声明存在性识别，不执行 xcodebuild/SwiftPM。
- 所有外部命令统一经 `proc::run_command_cancellable`：`env_clear` + 显式白名单、无 shell 拼接、超时、输出上限、自有进程组终止、取消感知、并发有界。

### 探针清单（命令、条件、cwd、结论）

| 探针 | 位置 | 条件 | cwd | 写入/网络风险 | 结论 |
|---|---|---|---|---|---|
| active toolchain / cargo metadata / cargo --version | rustmod.rs | 扫描含 Cargo.toml 项目/全局缓存 | 项目目录或 HOME | 直接执行工具链二进制；离线；不改 rustup/cargo 目录 | 安全，已负控 |
| rustup 子进程 | 已全部移除（仅测试内可能调用外部） | — | — | — | 删除 |
| git rev-parse/worktree/status/merge-base/cherry/show-ref/symbolic-ref | worktree.rs | 发现仓库/Worktree/复核 | 仓库/工作树 | fsmonitor/hook/optional-lock 关闭；只读 | 安全，已负控 |
| git worktree remove/prune | worktree_remove.rs | 用户确认执行清理 | 主仓库 | 写入型 Git 操作，仅执行阶段 | 设计内，计划复核+复核后校验 |
| go version/env | ecosystem.rs | 全局缓存探针 | HOME | GOTOOLCHAIN=local、GOTELEMETRY=off | 安全 |
| go clean -cache | execute.rs | 用户确认清理 Go 缓存 | HOME | 官方命令，GOCACHE 受控 | 设计内 |
| npm/pnpm/yarn/uv/python pip 版本/路径 | ecosystem.rs | 全局缓存探针 | HOME | 网络/自动安装/通知禁用；Python -I | 安全，已 spy 负控 |
| pnpm store prune / pip cache purge | execute.rs | 用户确认全局清理 | HOME | 官方命令、路径校验一致 | 设计内 |
| 项目脚本/build.rs/venv python/sitecustomize | 无 | 从不执行 | — | 负控验证未运行/未创建标记 | 安全 |

## 3. 负控实测（核心隔离测试 `tests/safety_test.rs`，6 项全绿）
- 缺失工具链隔离环境：fake RUSTUP_HOME/CARGO_HOME/HOME 保持空，项目树无变化（修复前 rustup 写入 `settings.toml`，红→绿）。
- 项目声明缺失 channel `9.9.9-nonexistent`：真实 rustup 工具链列表不变（未安装），项目无 `Cargo.lock`/`target`/`BUILD_SCRIPT_RAN`/`RUSTC_WRAPPER_RAN`。
- Git `core.fsmonitor` spy：探测期间 marker 不创建，`.git/index` 字节与 mtime 不变；正控（裸 `git status`）会触发 spy，证明测试敏感。
- 全量 fixture 扫描（Rust 固定缺失工具链+构建脚本/rustc wrapper spy、Git fsmonitor spy+ignored .env、Node preinstall 脚本、Python venv 自定义 python/sitecustomize、Go toolchain go1.99）：扫描前后整树（内容哈希/大小/mtime_ns/inode/权限）完全一致；所有 spy marker 不存在。
- 工具探针 spy：Python 实际 argv 含 `-I`；GOTOOLCHAIN=local、GOTELEMETRY=off、COREPACK_ENABLE_NETWORK=0、npm_config_update_notifier=false、RUSTUP_AUTO_INSTALL=0、RUSTUP_TOOLCHAIN 非空；PYTHONPATH 未泄漏。
- 真实用户目录只读扫描（见 validation.md）：扫描前后工具链目录/settings 未变；无项目文件由扫描修改的证据（见 manifest 对比）。

## 4. 测量边界（无法证明零副作用的部分）
- 未做内核级 syscall 追踪（如 `fs_usage`/`opensnoop`），零写入依赖隔离目录快照 + spy 标记 + 文档/探针清单审计；外部工具未来版本新增隐式写入不在证明范围。
- 真实用户目录存在其他 Agent 并发构建（CodeLeveler 等），项目树变化不能完全归因于扫描；本轮以工具链状态、项目源码/锁文件 mtime 及隔离负控交叉验证。
