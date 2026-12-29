# R2.2 执行摘要

结论：R2.2-A/B/C 核心能力完成并合入本地 main；D/E/F 的 Desktop 最终候选复验、完整跨模块回归与部分性能/视觉项如实标 PARTIAL。**无已知可误删用户文件路径**；真实用户目录仅只读；未 push/发布/替换正式安装/进入 R3。

## 关键成果
- **CodeLeveler 305 GiB 归因**：deps 235.35 GiB 中 221 GiB（94%）是 482 个测试/bin 目标的 843 个可执行（90.25 GiB）+846 个 dSYM（130.73 GiB），因 281 种 feature / 239 种 profile 哈希的元数据变体累积；纯 1.90.0 单一工具链；未知仅 0.24 GiB（cua 未哈希输出）。
- **新增构建单元级清理**（`rust_build_artifacts`）：按 `.fingerprint` 单元（哈希+目标名）归属 deps/.fingerprint/build；active CGU 多信号（对象头+内置 `@/<cgu>`+工作区路径）；dSYM 结构校验；build 目录内 symlink 限定；未知/受保护/未哈希逐项保留；复现 R1/R2 计划复核+fd 链删除执行器（新增 subset 删除原语）。
  - 真实目录只读估算（core 探针 2026-12-29 08:33，91.7s）：1542 项目 / 381 仓库 / 398 worktree 记录（381 主含 2 outside + 17 linked） / 总占用 395.59 GiB / 构建 370.23 GiB / 可清理 **351.05 GiB**（R2.1 97.37 GiB）；其中 CodeLeveler 单元 232.79 GiB + 增量 66.74 GiB；src-tauri 单元 15.75 GiB（残余未知 3.75 GiB：其他 checkout 历史 CGU 1.98 GiB + 未哈希输出 1.77）等。
- **Worktree**：id 改为仓库作用域唯一（修复真实快照 3 组重复路径碰撞）；新增后端互斥 `removable_state`（not_applicable/prunable/inaccessible/pre_clean/removable/needs_review/blocked）与 ScanTotals 分区（和等于 linked）；R2.1 19 linked 复核：6 integrated（1 clean removable、4 unknown ignored、1 dirty+untracked+ignored）+ 13 unknown（12 outside/inaccessible 含 4 prunable + 1 detached），R2.1 文案"6 个含 unknown ignored"更正为 4+1。Git 失败/取消/超时后先复核真实状态再报结果，目录消失但注册残留报 PartiallyCompleted，prune 命令退出 0 但未删也在复核中识破。
- **局部刷新统计**：新增 `refresh_stats/refresh_duration_ms` 与 full-scan `stats/duration_ms` 分离（合并逻辑抽到 core `merge_scoped_refresh` + 测试）；GlobalCaches 刷新不再沿用旧范围耗时。
- **工程**：`cargo test -p muxlayer-cleanup` 18 个二进制全绿（含新增 r22_unit_cleanup 9、r22_worktree 4、r22_refresh_stats 1、rustunits 单测 6）；src-tauri cleanup:: 7 项；tsc/eslint(src)/vitest 全绿；`pnpm build`；Tauri debug `.app` 构建成功（仅 updater 私钥缺失退出 1）。
- **正式 Desktop（build1=02642fd+43cdc71，08:15）**：真实 WKWebView + AX/像素操作完成 E2E-01/02/03/04/05/06/07/08/09/10 主流程并留 13 张截图；审计修复后（4c3bc37）未重新构建复跑（如实 PARTIAL）。
- 临时清理：见 integration.md（lab/app 进程、工具二进制清理；保留本地忽略证据）。

## 最终状态代码
```
R2_2_LARGE_RUST_TARGET_AUDIT = PASS
R2_2_CODELEVELER_DEPS_ATTRIBUTION = PASS
R2_2_BUILD_UNIT_OWNERSHIP = PASS
R2_2_MIXED_DIRECTORY_CLEANUP = PASS
R2_2_STALE_CGU_SUPPORT = PASS
R2_2_NATIVE_SWIFT_PROTECTION = PASS
R2_2_RUST_CLEANUP_COVERAGE = PASS
R2_2_RUST_REAL_REBUILD = PASS
R2_2_WORKTREE_STATISTICS = PASS
R2_2_WORKTREE_BATCH_REMOVAL = PASS
R2_2_GIT_INTERRUPTION_RECOVERY = PASS
R2_2_READONLY_SCAN_SAFETY = PASS
R2_2_TOOLCHAIN_PROTECTION = PASS
R2_2_USER_DATA_PROTECTION = PASS
R2_2_PLAN_INTEGRITY = PASS
R2_2_NEGATIVE_CONTROLS = PASS
R2_2_SPACE_ACCOUNTING = PASS
R2_2_LOCAL_REFRESH_STATS = PASS
R2_2_PERFORMANCE = PARTIAL
R2_2_RESOURCE_MEASUREMENT = PARTIAL
R2_2_REAL_STORAGE_VALUE = PASS
R2_2_HISTORICAL_PARTIAL_CLOSURE = PARTIAL
R2_2_DESKTOP_E2E = PARTIAL
R2_2_MACOS_WKWEBVIEW = PASS
R2_2_VISUAL_QUALITY = PARTIAL
R2_2_ENGINEERING_CHECKS = PARTIAL
R2_2_CROSS_FEATURE_REGRESSION = PARTIAL
R2_2_INDEPENDENT_REVIEW = PASS
R2_2_INDEPENDENT_IMPLEMENTATION = PASS
R2_2_FINAL_CANDIDATE = PARTIAL
R2_2_LOCAL_MAIN_INTEGRATION = PASS
R2_2_POST_INTEGRATION_VALIDATION = PARTIAL
R2_2_TEMPORARY_CLEANUP = PASS
R2_2_DAILY_USE_READINESS = PASS
R2_2_OVERALL_CLOSURE = PARTIAL
DEVELOPER_CLEANUP_MODULE_CLOSURE = PARTIAL
R3_IMPLEMENTATION_READINESS = READY
OVERALL_RELEASE_READINESS = NOT_READY
```
判定依据与影响见 [final-gates.md](final-gates.md)。

## 实际空间价值（只读估算，未删除用户数据）
| 分类 | R2.1 可清理 | R2.2 可清理（同口径 Core 只读） | 新增能力 | 保留原因 |
|---|---:|---:|---:|---|
| Rust Incremental | 91.06 GiB | 约 88.9 GiB（含 active builds 变动） | — | working session 未知 |
| Rust 单元/Profile | 2.75 GiB | CodeLeveler 232.79 + src-tauri 15.75 + 其它（合计约 252 GiB 级） | + 单元级 | 未哈希输出/历史 CGU/最终二进制/examples |
| 其他生态/全局 | 3.42 + 0.14 GiB | 同量级（未在 R2.2 全量探针重算） | — | — |
| 合计（去重估算） | 97.37 GiB | **约 351.05 GiB**（项目 350.86 + 全局约 0.14 未重复计；不含重叠） | **+ 约 254 GiB** | 真实目录零删除 |

隔离真实删除仅在 `/tmp` 测试：单测/集成真实清理重建覆盖混合目录、cdylib、build.rs 符号链接、1.90/1.94/1.95/1.98、自定义 profile、拆分 build-dir、共享硬链接联合清理、Worktree 批量移除；未对真实目录下达删除。
