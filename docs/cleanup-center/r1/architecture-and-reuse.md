# 架构与复用

## 分层

1. **纯 Rust 核心 `muxlayer-cleanup`**：不依赖 Tauri/前端；扫描、保护、Rust/Worktree 分析、计划、执行器、fd 安全。`#![forbid(unsafe_code)]`，平台特定部分通过 `rustix` 安全封装使用（`openat/statat/unlinkat/flock`）。
2. **Desktop 适配 `src-tauri/src/cleanup/`**：`CleanupManager` 持有单飞扫描、代次 guard、计划存储、执行互斥；命令层仅做参数/JSON 解析；事件经现有 Tauri event 系统推送；历史/设置走现有 SQLite 连接池。
3. **前端**：zustand store 管理扫描/选择/计划/结果/历史；所有安全决策由后端权威完成，前端只提交候选 ID 与确认 token，不提交路径。

## 复用的既有基础设施

- SQLite：`agentgate.db` 同一连接池；`ensure_additive_tables()` 中新增 4 张 `cleanup_*` 表，既有表与 `CURRENT_SCHEMA_VERSION=12` 均不改动。
- 事件/错误/命令注册：`tauri-specta` 的 `collect_commands!/collect_events!` 与 `bindings.ts` 自动生成。
- UI：现有 `Button/Dialog/Notice/Tag/Inspector/Loading/Field/Toast`、Tailwind 设计 token、lucide 图标、`MessageTable` 中英文 i18n。
- 原生目录选择：macOS 主线程 `NSOpenPanel`（async + oneshot），未新增 Tauri 插件/权限；Finder 定位用 `/usr/bin/open -R` 并限制在授权根目录内。
- 进程执行：核心自研 `proc.rs`（无 shell、清空环境、stdin null、10s 超时、输出上限、超时 kill），仅调用 Cargo 与 `/usr/bin/git` 官方工具。

## 关键安全设计

- **保护优先**：内置保护不可关闭（系统路径、`.env*`、密钥、`.ssh/.gnupg`、`.git`、Agent 数据/指令、MuxLayer 自身）；用户 path/pattern/exclude 规则仅追加；所有入口（扫描、计划、执行）共用 `ProtectionPolicy`。
- **计划是唯一权威**：后端用选择 ID 从当前快照取候选，过滤/去重/重校验，不可由前端传路径；计划绑定 `scan_id` + generation + 10 分钟 TTL + token；`PlanStore` CAS 执行一次。
- **双重复核**：创建计划复核一次；执行时按 profile 分组持有已验证 Cargo 锁（`flock LOCK_EX|LOCK_NB`，锁 fd 身份快照匹配）期间逐项再复核授权根/保护/元数据/构建锁/精确单元快照。
- **fd 相对删除**：`open_dir_chain` 从 `/` 逐段 `O_NOFOLLOW|O_DIRECTORY`；`delete_unit` 在已打开目录 fd 上重新快照并完全比对，再逐文件 `fstatat(AT_SYMLINK_NOFOLLOW)` + `unlinkat`，最后 `unlinkat(REMOVEDIR)`；不跟随符号链接、不删除未知/非白名单文件；取消在文件间生效，不回滚已完成删除。
- **构建互斥**：Cargo 1.95 实测锁位于 `<profile>/.cargo-lock`（自定义 build-dir 时 target 与 build 两处都检查并持锁）；缺失/不可读锁视为 Unknown 保守跳过；仅 `cargo 1.95.x` 开放清理。
- **Worktree 只读**：git 参数数组 + 净化 env + `-c core.fsmonitor=false -c core.hooksPath=/dev/null`，只调用 `worktree list`/`status`/`rev-parse`/`merge-base`/`rev-list`/`cherry` 等只读命令；R1 无任何 remove/prune/branch 删除入口。
