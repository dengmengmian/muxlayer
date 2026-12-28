# MuxLayer Cleanup Center R2 总结

> 完整证据与细节见本目录其余文档；本文件为面向交付评审的总结入口。

## 1. 最终结论

Cleanup Center R2 核心交付已完成并合入本地 `main`；整体发布资格仍为 `NOT_READY`（缺正式 updater 签名/公证、可选生态与完整 Cargo 兼容矩阵未全部真实覆盖）。

- 已完成真实验收：Rust 深度 Profile 清理（隔离 lab 完整模式真实清理 9 项，重新构建、测试、运行成功）、Git Worktree 安全移除/prune/保留分支、Node.js、Go、Python 真实清理与恢复。
- 部分覆盖/环境边界：Cargo 1.94/1.98 仅能力规则/fixture（本机真实仅 1.95.0）、Yarn/uv 未安装仅只读、Swift/Xcode 只读、Electron 全局缓存仅测试/隔离验证、Cargo/npm/Go module 等全局缓存只读、100 万文件压力与 R1 历史二进制直接性能对比未做。
- 真实用户开发目录（`~/Develop/app/`）**仅只读分析，未清理任何文件**；所有真实删除仅在 `/tmp/muxlayer-cleanup-center-r2-lab` 隔离环境执行并已清理。
- 重要事件：首次真实扫描曾触发项目 `rust-toolchain` 使 rustup 自动安装/破坏 stable 链接；已清理扫描创建的工具链并恢复 stable→1.95.0；产品修复为固定当前工具链、`RUSTUP_AUTO_INSTALL=0`、含 rust-toolchain 配置项目只读。后续扫描复核工具链未再变化。已如实记录在 `issue-ledger.md`。

## 2. 最终状态码

```text
R2_R1_REMEDIATION = PARTIAL
R2_INDEPENDENT_IMPLEMENTATION = PASS
R2_A_RUST_DEEP_CLEANUP = PASS
R2_A_CARGO_COMPATIBILITY = PARTIAL
R2_A_REAL_REBUILD = PASS
R2_B_WORKTREE_ANALYSIS = PASS
R2_B_WORKTREE_SAFE_REMOVAL = PASS
R2_B_BRANCH_PRESERVATION = PASS
R2_C_NODEJS = PASS
R2_C_GO = PASS
R2_C_PYTHON = PASS
R2_C_OTHER_ECOSYSTEMS = PARTIAL
R2_C_GLOBAL_CACHE = PARTIAL
R2_D_REAL_USER_READONLY_ANALYSIS = PASS
R2_D_REAL_USAGE_VALUE = PASS
R2_DATA_PROTECTION = PASS
R2_FILESYSTEM_SAFETY = PASS
R2_PLAN_INTEGRITY = PASS
R2_NEGATIVE_CONTROLS = PASS
R2_REAL_BATCH_CLEANUP = PASS
R2_DESKTOP_E2E = PARTIAL
R2_MACOS_WKWEBVIEW = PASS
R2_VISUAL_QUALITY = PASS
R2_PERFORMANCE = PARTIAL
R2_ENGINEERING_CHECKS = PASS
R2_CROSS_FEATURE_REGRESSION = PARTIAL
R2_INDEPENDENT_REVIEW = PASS
R2_LOCAL_MAIN_INTEGRATION = PASS
R2_POST_INTEGRATION_VALIDATION = PASS
R2_TEMPORARY_CLEANUP = PASS
R2_DAILY_USE_READINESS = PASS
R2_OVERALL_CLOSURE = PARTIAL
R3_IMPLEMENTATION_READINESS = READY
OVERALL_RELEASE_READINESS = NOT_READY
```

## 3. 真实用户目录只读分析（脱敏）

| 指标 | 实测 |
|---|---:|
| 扫描对象 / 项目 / Worktree | 1,182,119 / 1,548 / 398（381 仓库） |
| 项目已知分配占用 | 194,658,471,936 B ≈ 181.3 GiB |
| 识别构建产物占用 | 168,443,367,424 B ≈ 156.9 GiB |
| 项目可清理保守估算 | 58,124,083,200 B ≈ 54.13 GiB（643 候选） |
| 全局可清理估算 | 149,426,176 B ≈ 142.5 MiB |
| 合计保守可清理 | 58,273,509,376 B ≈ 54.27 GiB |
| 扫描耗时 / 峰值 RSS | 100,062 ms / 156.6 MB |
| 元数据失败 | 25 处 |

| 分类 | 可清理估算 | 说明 |
|---|---:|---|
| Rust Incremental | 26.18 GiB（605 候选） | R1 已有能力 |
| Rust Profile bundle | 24.53 GiB（9 bundle） | R2 深度清理新增 |
| Node node_modules | 2.77 GiB | 需重装恢复 |
| Node 项目缓存 | 667 MiB | 工具重建 |
| Go Build Cache + pip | 142.5 MiB | 官方命令 |
| pnpm sibling Store | 241 MiB | 只读（版本不匹配） |
| 其余受保护/旧工具链构建 | 约 105+ GiB 未开放 | 含 Cargo 1.90/工具链固定只读项目 |
| Worktree 总占用 | 113.7 GiB（与项目内 target 重叠） | 不可与项目 target 相加 |

- R1 仅增量清理约 26.2 GiB；R2 新增约 30.16 GB（profile 26.34 GB + Node 3.68 GB + 全局 0.15 GB）。
- Worktree 398 个：integrated 67、unknown 323、unmerged 8；dirty 17、untracked 34、ignored 50（受保护 ignored 45）、prunable 4、outside 12、detached 6；数据检查约 1 个候选（195,756,032 B）但未经活跃任务复核，不纳入默认推荐，本轮未移除。
- 真实目录存在其他 Agent 并发 `cargo test` 的背景活动；不可确认项标 UNKNOWN，不夸大收益。详细本地私人清单在忽略目录 `docs/dev/cleanup-center-r2/evidence/reports/real-user-scan.json`。

## 4. 真实清理与恢复（隔离 lab）

| 生态 | 对象 | 结果 |
|---|---|---|
| Rust | 真实 Cargo 项目 Incremental + Profile | 完整模式 9 项真实清理；源码/lock/候选二进制完整；重建、测试、运行成功 |
| Node | 临时项目 node_modules + `.next/cache` | 清理后源码/锁完整；隔离缓存离线 `npm install` + 运行成功 |
| Python | `.venv` + `__pycache__` | 清理后重建 venv、安装依赖、运行成功；唯一字节码阻止；系统 Python 未动 |
| Go | 隔离 GOCACHE | `go clean -cache` 67MB→约 8KB；重建/测试/运行成功；modcache/GOPATH 未动 |
| Worktree | 临时仓库已合并工作树/批量/prune | 目录消失、注册正确、分支存在且 HEAD 一致、其他工作树/主工作树未变 |
| 全局 | Go/pip/pnpm/Electron（隔离） | 路径校验/白名单/保护规则/恢复测试通过 |

## 5. 安全与审计

- 核心 crate 70 测试、Tauri store 6 测试、前端 71 文件 968 测试、fmt/clippy/tsc/eslint/prettier/build 全部通过。
- 独立前后端审计完成，无 critical；已修复高/中风险：Electron 缓存 leaf symlink 越界、探针环境/rustup 自动安装、pip cwd sys.path、Worktree/prune excluded/授权根保护、官方命令缓存保护、崩溃恢复汇总重算、Worktree 复核异常记部分完成、命令失败实际释放、进程组+有界管道、重复 buildCleanable 计数。
- 低风险残余已披露：计划期硬链接聚合保守、deps 命名白名单非精确哈希集、执行中并发扫描展示竞争、最终目录 TOCTOU 极小窗口、ignored 内容一律阻止、外部 Agent 活跃状态 `unknown` 边界。

## 6. 工程集成

| 项 | 值 |
|---|---|
| 原 main HEAD | `4e6711512f0dec03ad004406033b7dc7d4d70e48` |
| 开发分支/候选 | `cleanup-center-r2` / `b8121588ee7b13a68fb96ff680328f7ef26d02c1` |
| 候选 tree | `ae5b95d8f2831a3bdaedcf861dfb00056c047999` |
| 集成方式 | `git merge --ff-only cleanup-center-r2` |
| 集成后 main HEAD（代码合并） | `b8121588ee7b13a68fb96ff680328f7ef26d02c1` |
| 后续文档提交 | 见 `git log -1`（仅 docs，不影响应用 tree） |
| 最终 `.app` | `/Users/mengmian/Develop/app/dengmengmian/MuxLayer/src-tauri/target/debug/bundle/macos/MuxLayer.app` |
| 二进制 SHA-256 | `b0bf253553f92636fd3cb83f6d2618c434c2878e403d3874abcda46c0cd9911c` |
| 构建命令/退出码 | `MUXLAYER_DATA_DIR_ID=com.mengmian.agentgate.cleanup-r2-lab pnpm tauri build --debug --bundles app` → 1（仅缺 updater 私钥；app 本体已生成） |
| 集成后验收 | 最终 main 隔离启动真实 WKWebView：扫描 22 项目（65.9 MB/可清理 58.6 MB）、Worktree 10 个及阻止原因、全局缓存页正常；候选同 tree 证据复用 |
| 临时清理 | lab/harness/perf/audit target/log/axdo/隔离 app data 已删；开发 Worktree 与已合并本地分支已删；无残留进程 |
| 本机/远程 | 未替换 `/Applications/MuxLayer.app`；未 push/PR/Tag/Release；未进入 R3 |

## 7. 文档导航

- 基线与架构：[baseline.md](baseline.md)、[architecture-and-reuse.md](architecture-and-reuse.md)
- R1 收口与审计：[r1-remediation.md](r1-remediation.md)、[independent-review.md](independent-review.md)
- 生态能力：[rust.md](rust.md)、[worktree.md](worktree.md)、[ecosystems.md](ecosystems.md)
- 安全与恢复：[security.md](security.md)、[issue-ledger.md](issue-ledger.md)
- 验收数据：[validation.md](validation.md)、[integration.md](integration.md)
- 边界与门禁：[known-limitations.md](known-limitations.md)、[final-gates.md](final-gates.md)
- 自主实现与许可证：[independent-implementation.md](independent-implementation.md)、[dependency-and-license-audit.md](dependency-and-license-audit.md)