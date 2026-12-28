# 独立审计与修复

由未参与对应模块实现的独立审计 Agent 分别复核前端交互与后端安全，主 Agent 逐项复现/修复/回归。

## 前端审计

发现并修复：
- Worktree 检查器切换 tab 后残留、窄窗口裁剪。
- 详情移除按钮未清理隐藏选择可能误删未选中 Worktree；header 全选未按筛选结果；缺少隐藏已选提示/取消隐藏；选中字节统计口径错误。
- 详情清理按钮作用到全部资产且字节数误导；改为仅 Rust 产物/清空选择。
- Rust 标准模式默认选中未过期/不适用行 → `defaultSelected` 过滤；checkbox label 重名 → 唯一名称+profile/triple。
- PlanDialog 轮询遇瞬时错误提前停止 → 连续失败重试上限；混合 Worktree 计划守卫；interrupted/recovery 标题与计数；错误/历史错误本地化。
- 历史 breakdown 未剔除 interrupted；新增 interrupted 计数与显示。
- R2 后端原因/证据/恢复中文文案英文化（新增 ~150 条 exact/正则规则）。
- 文案过时（R1 “后续阶段提供移除”）、重复/不明确 aria label、全局缓存 project_name 错误显示。

## 后端安全审计（结论：无 critical；逐项处理）

| 级别 | 问题 | 修复 | 回归 |
|---|---|---|---|
| 高 | Electron 缓存 leaf 为 symlink 时 canonicalize 指向目标（如 Documents）并被允许删除 | 仅接受 `symlink_metadata` 真实目录；allowlist 只解析父级；scan/revalidate 双重拒绝；新增回归测试 | `ecosystem_test::electron_cache_symlink_is_never_resolved_or_allowlisted` |
| 中 | 探针环境未禁止 rustup 自动安装/更新、go/pip 探针与官方命令 cwd=None、pip cwd 在 sys.path、相对路径变量回退 | `RUSTUP_AUTO_INSTALL=0`/`RUSTUP_NO_UPDATE_CHECK=1`/固定 active `RUSTUP_TOOLCHAIN`；所有探针与官方命令 cwd=HOME；`PYTHONSAFEPATH=1`；路径变量必须绝对；统一 rustup 安全环境 | 核心测试 + 工具链只读复核 |
| 中 | Worktree 移除只查 protected 未查 excluded；prune 无 policy 且未校验 repo_root 授权根 | 移除/prune 增加 `is_excluded`、主仓库保护/范围、注册路径规则；计划调用传入 policy | worktree 测试全绿 |
| 中 | 官方命令型全局缓存（go/pnpm/pip）忽略保护/排除规则 | scan 过滤并同步 Info 状态；revalidate 校验缓存路径 policy；新增测试 | `ecosystem_test::protected_global_command_cache_is_not_cleanable_or_plannable` |
| 中 | 崩溃恢复只改 status，不重算已完成项汇总 | 同事务按明细聚合 completed/skipped/failed/freed（RED→GREEN） | `store::interrupted_history_recomputes_summary_from_persisted_items` |
| 中 | Worktree 命令成功但复核异常被记 Skipped/0 字节 | 复核失败记 `PartiallyCompleted` 并计入实际释放 | worktree_remove 测试 |
| 中 | 官方命令非零/超时 freed 恒 0 | 失败/取消路径重算目录 before/after 计入部分释放 | execute 测试 |
| 中 | 只 kill 直接子进程，孙进程持管道可无限阻塞 | rustix 安全 API 将本次子进程放入自有进程组并 kill group；reader 用有界 channel + 限时收集（RED 3.03s→GREEN；禁 unsafe 约束保持） | `proc::tests::timeout_reaps_grandchildren_holding_stdout_pipe` |
| 中 | Worktree buildCleanable 重复累加 profile | 直接复用 scan 已汇总的 project cleanable/count | 核心测试 + 最终 UI 扫描 |
| 低 | Plan static_code 丢失若干原因码；多 target 取消/部分删除状态；命令失败计数 | 原因码透传；任意已删除后未完成统一 PartiallyCompleted；失败记录 freed/after files | 核心测试 |
| 低 | 硬链接计划会计跨选中目标未按 `(dev,ino)` 聚合；deps 白名单仍偏宽；`start_scan` 与执行并发；执行前过期未开始项标记 Interrupted | 未在截止前重构；记为已知残余（见 known-limitations）；不影响已运行的快照复核/执行前重验证安全边界 | 待后续 |
