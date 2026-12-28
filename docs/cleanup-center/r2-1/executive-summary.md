# R2.1 执行摘要

## 结论

- R2.1-A 至 F 六个子阶段均已推进：扫描只读/工具链保护、Cargo 多版本与固定工具链、Worktree 分类与预清理、性能/快照/局部刷新、真实产品验收、独立审计/修复/收口。
- 核心安全边界成立：扫描不再经过 rustup proxy，不安装/切换工具链，不执行项目脚本，不写用户项目与全局缓存；所有探针统一结构化、受控环境、超时/输出上限/取消/进程组回收；截断输出 fail-closed。
- 真实用户 `~/Develop/app` 仅做只读分析：工具链目录与 `settings.toml` 哈希/时间不变；无任何真实项目/缓存/Worktree/分支/工具链删除或修改；所有真实删除/重建都在独立 `/tmp` lab 中进行。
- 真实目录最终只读快照（2026-12-29 00:55:45 CST）：1548 项目、381 Git 仓库、400 Worktree 记录（381 主树 + 19 额外 Linked，6 已集成、13 无法确认）；总额 387.19 GiB、构建 361.81 GiB、项目可清理 97.23 GiB + 全局 0.14 GiB；对比 R2 历史 54.13/54.27 GiB，增量主要来自其他 Agent 外部构建结束后的增量解锁与固定 1.90 项目开放，Profile 类因归属证据收紧从 24.53 → 2.75 GiB。
- 独立审计发现 1 高 / 4 中 / 6 低；高与中全部修复并补测试（固定工具链 rustup 语义/祖先查找/pinned 真实 cargo 探针、并发配置 epoch 失效、可再生范围收紧、截断输出、并行去重）；低风险修复 5 项、1 项（局部刷新 stats 口径）明确限制。
- 已按授权合入本地 main（见 integration.md）；未 push、未创建 PR/Tag/Release、未替换 `/Applications/MuxLayer.app`、未进入 R3。

## 最终状态代码

```
R2_1_RUSTUP_INCIDENT_REVIEW = PASS
R2_1_SCAN_SIDE_EFFECT_SAFETY = PASS
R2_1_TOOLCHAIN_PROTECTION = PASS
R2_1_EXTERNAL_PROBE_SAFETY = PASS
R2_1_RUST_VERSION_COMPATIBILITY = PASS
R2_1_RUST_SPACE_ATTRIBUTION = PASS
R2_1_RUST_CLEANUP_COVERAGE = PASS
R2_1_RUST_REAL_REBUILD = PASS
R2_1_WORKTREE_CLASSIFICATION = PASS
R2_1_WORKTREE_IGNORED_HANDLING = PASS
R2_1_WORKTREE_REAL_REMOVAL = PASS
R2_1_WORKTREE_BRANCH_PRESERVATION = PASS
R2_1_SCAN_PERFORMANCE = PARTIAL
R2_1_SCAN_SNAPSHOT = PASS
R2_1_LOCAL_REFRESH = PASS
R2_1_SPACE_ACCOUNTING = PASS
R2_1_REAL_USER_READONLY_ANALYSIS = PASS
R2_1_REAL_USER_DATA_UNCHANGED = PASS
R2_1_REAL_CLEANUP_VALUE = PASS
R2_1_DATA_PROTECTION = PASS
R2_1_NEGATIVE_CONTROLS = PASS
R2_1_DESKTOP_E2E = PARTIAL
R2_1_MACOS_WKWEBVIEW = PASS
R2_1_VISUAL_QUALITY = PARTIAL
R2_1_ENGINEERING_CHECKS = PARTIAL
R2_1_CROSS_FEATURE_REGRESSION = PARTIAL
R2_1_INDEPENDENT_REVIEW = PASS
R2_1_INDEPENDENT_IMPLEMENTATION = PASS
R2_1_LOCAL_MAIN_INTEGRATION = PASS
R2_1_POST_INTEGRATION_VALIDATION = PASS
R2_1_TEMPORARY_CLEANUP = PASS
R2_1_DAILY_USE_READINESS = PASS
R2_1_OVERALL_CLOSURE = PARTIAL
R3_IMPLEMENTATION_READINESS = READY
OVERALL_RELEASE_READINESS = NOT_READY
```

## 与 R2 对比（同真实目录，只读）

| 指标 | R2 | R2.1 最终快照 | 说明 |
|---|---:|---:|---|
| 项目/仓库/Linked | 1548 / 381 / 未准确区分 | 1548 / 381 / 19 额外（主树 381 另计） | 口径修正 |
| 项目已知占用 | 181.3 GiB | 387.19 GiB | 外部构建数据增长（CodeLeveler target 302 GiB） |
| 构建产物 | 156.9 GiB | 361.81 GiB | 同上 |
| 项目可清理 | 54.13 GiB（Rust Inc 26.18 / Profile 24.53） | 97.23 GiB（Inc 91.06 / Profile 2.75 / Node 3.42 / 其他） | Inc 开放扩大 + 外部数据；Profile 因证据收紧减少 |
| 全局可清理 | 142.5 MiB | 142.5 MiB | 一致 |
| 总可清理 | 54.27 GiB | 97.37 GiB | +43.1 GiB |
| Worktree 推荐移除 | 约 1（398 记录混合主树） | 1（分母 19 额外 Linked） | 主树不再误计 |
| 真实目录扫描耗时 | 100,062 ms | 56,081 ms（build4，UI 约 63s） | 约 −38~44%，未稳定 <60s；其他 Agent 并发构建影响 |
| 元数据失败 | 25 | 25 metadata_failed + 7 permissionDenied（并发期间，incomplete） | 根因分类清楚，不静默清零 |

详见 [final-gates.md](final-gates.md)、[accounting.md](accounting.md)、[validation.md](validation.md)。