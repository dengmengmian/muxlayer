# R9 问题追踪（R9-001～R9-031）

状态：`FIXED` 已完成并有测试；`PARTIAL` 仅部分行为修复；`NOT_EXECUTED` 未实施；`UNCHANGED` 保持原安全边界未修改。

| ID | 问题 | 本轮状态 | 证据 / 说明 |
|---|---|---|---|
| R9-001 | Windows 核心编译错误 | PARTIAL | `cargo check --target x86_64-pc-windows-msvc --offline` 0 error；`rustunits` 改用 `fsmeta::MetaExt`；`disk::volume_info` 非 Unix 返回 `None`。Windows 身份/分配大小仍为保守占位（见 R9-003） |
| R9-002 | Windows 执行/隔离/恢复 stub | NOT_EXECUTED | 非 Unix 仍拒绝破坏性操作 |
| R9-003 | Windows 文件身份与空间计量占位值 | NOT_EXECUTED | `fsmeta` 非 Unix：dev/ino=0、nlink=1、blocks=0（已停止用逻辑大小冒充分配大小，但尚未实现 Win32 真实字段） |
| R9-004 | 多遍遍历/单线程/无原生批量枚举 | PARTIAL | 新增统一 `inventory` 模块（macOS getattrlistbulk + 有界并行）并接入 accounting 与 `size_project`；disk/large/dupes/snapshot 仍各自遍历 |
| R9-005 | Cargo 1.98 split build-dir 漏识别 | FIXED | `fs_safety_unix.rs` 支持 `.cargo-build-lock`/`.cargo-lock`/`.cargo-artifact-lock`，遍历所有锁探测；`rustmod.rs` 使用实际锁路径；回归 `scan_rust_test`、`cargo_lock_test`、`r22_unit_cleanup_test`、`r23_hardening_test` |
| R9-006 | 开发扫描多次遍历与大量子进程 | PARTIAL | 项目 sizing 改为单次 Inventory 遍历；discovery 仍独立，cargo metadata/外部进程治理未开始 |
| R9-007 | 五阶段串行扫描与结果不共享 | NOT_EXECUTED | — |
| R9-008 | 首批有效结果延迟 | NOT_EXECUTED | — |
| R9-009 | 扫描范围与文案不一致 | NOT_EXECUTED | — |
| R9-010 | APFS Clone 释放高估 | NOT_EXECUTED | 仍未识别 clone id；`clone_uncertain` 仍为 true |
| R9-011 | buildBytes 仅按目录名称判断 | PARTIAL | 新增 `build_dir_has_evidence`：需对应生态证据或 Cargo `build_prefixes`；`protected_bytes` 改为仅扣减构建域可清理字节。仍有生态内目录名推断，未达到规则/证据统一口径 |
| R9-012 | 无真实持久索引与事件增量 | NOT_EXECUTED | — |
| R9-013 | 跨模块去重与 reclaimable 错误 | PARTIAL | `make_tree_asset` 在 `cleanable=false` 时 `reclaimable_bytes=0`；跨模块/跨项目统一去重未实现 |
| R9-014 | Windows 缺少保护策略 | NOT_EXECUTED | — |
| R9-015 | 大量清理规则缺失 | NOT_EXECUTED | — |
| R9-016 | 重复文件硬链接漏报 | FIXED | 每个 inode 仅一个代表参与内容比较；硬链接路径以 `hardlink_paths` 暴露；nlink>1 副本不计入 reclaimable 估算；新增 `r5_dupes_test::hardlinked_object_grouped_with_independent_content_copy`；前端类型与重复文件页展示别名 |
| R9-017 | 重复检测缓存/并发/Clone 计量 | NOT_EXECUTED | — |
| R9-018 | macOS 卸载及残留模型不足 | NOT_EXECUTED | — |
| R9-019 | Windows 应用管理能力缺失 | NOT_EXECUTED | — |
| R9-020 | Python 重复扫描、Swift .build 问题 | NOT_EXECUTED | — |
| R9-021 | 智能清理规则覆盖不足 | NOT_EXECUTED | — |
| R9-022 | Git 跟踪 node_modules 仍可清理 | FIXED | 新增 `git_root_for` + `git_tracked_under`（只读 `git ls-files -z`，硬编码安全 Git 配置）；tracked 或检查失败均阻断并归零 reclaimable；新增 `ecosystem_test::git_tracked_node_modules_is_not_cleanable_and_zero_reclaimable_when_blocked` |
| R9-023 | 整盘扫描范围/内存/未知空间 | NOT_EXECUTED | — |
| R9-024 | purge 释放量可信度 | NOT_EXECUTED | — |
| R9-025 | 空间统计字段语义混叠 | PARTIAL | `protected_bytes` 不再从 build 中扣减依赖域可清理值；其余 Accounting 字段/置信度未统一 |
| R9-026 | 全量 JSON、IPC 和轮询 | NOT_EXECUTED | — |
| R9-027 | 测试环境依赖和 Windows CI | PARTIAL | 测试 cargo 命令显式禁用 `rustc-wrapper`、启用增量；r21 动态选择已验证工具链；pnpm 隔离环境缺 corepack 缓存显式 skip。本机无 1.94/1.95，多工具链实跑 skip；未新增 Windows CI |
| R9-032 | Git tracked 检查在嵌套项目失效 | FIXED | 统一在项目目录执行 `git ls-files -z -- :(literal)node_modules`；仓库探测权限/IO 错误保守 Unknown；plan 阶段重新检查；新增 monorepo/中文空格/worktree/扫描后跟踪测试 |
| R9-033 | 测试路径子串匹配 | FIXED | `contains("tracked")` 误匹配 `untracked`；改为精确路径比较；确认是 ecosystem 偶发失败根因 |
| R9-034 | Cargo 多锁执行安全 | FIXED | 扫描保存全部锁身份；计划校验锁集合完全一致；执行按稳定顺序获取全部锁并拒绝锁集合变化；新增次锁占用/扫描后新增锁回归测试 |
| R9-035 | 高负载偶发测试失败 | PARTIAL | ecosystem 根因已修复；r21 失败经 15 次单测+10 次整 binary+高负载全量均未复现，补强诊断与显式增量环境 |
| R9-036 | 测试跳过与通过证据 | PARTIAL | 报告区分实际通过断言与环境 skip；pnpm/1.94/1.95 仍未实际验证 |
| R9-028 | 启动项只读安全边界 | UNCHANGED | 未修改启动项能力，保持只读 |
| R9-029 | 智能扫描重复遍历、条目膨胀 | NOT_EXECUTED | — |
| R9-030 | Library/隐藏目录粗粒度排除导致漏扫 | NOT_EXECUTED | — |
| R9-031 | 官方清理命令隔离执行验证缺失 | PARTIAL | 现有 Go 官方命令测试通过；pnpm 因隔离 HOME 无 corepack 缓存且无网络，测试显式 skip（非通过） |
