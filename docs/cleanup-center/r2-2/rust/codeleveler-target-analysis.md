# R2.2-A / B：CodeLeveler 大型 Rust 构建目录只读归因与构建单元级清理

数据时间：2026-12-29 07:32–07:57 CST（只读；目标目录正被其他 Agent 持续构建，数值为采样时间点）。
原始只读审计：`docs/dev/cleanup-center-r2-2/evidence/codeleveler-target-audit.json`（本地忽略，含完整路径）。
工具：`docs/dev/cleanup-center-r2-2/tools/target_audit.py`（只读元数据/`.fingerprint`/文件头）+ 正式 Core 扫描探针（只读）。

## 1. 结论（第一性原理）

- CodeLeveler `target` 当前约 **305 GiB**（`du -sk` 2026-12-29 07:33 为 304.93 GiB；正式 Core 扫描 07:5x 统计 build 307.01 GiB）。其中 **deps 235.35 GiB、incremental 70.52 GiB、.fingerprint 0.09 GiB、build 0.55 GiB、examples 0.94 GiB、profile 根二进制 0.45 GiB**。
- deps 的 235.35 GiB 中 **99.9%（235.10 GiB / 13,355 条）可按 Cargo `.fingerprint` 构建单元强归属**；真正无法归属的仅 **13 条 / 0.24 GiB**：`cua_driver_sdk.d`、`libcua_driver_sdk.dylib`、`libcua_driver_sdk.rlib`、`libcua_driver_sdk.dylib.dSYM`（cdylib/staticlib 未哈希最终输出，0.24 GiB）与 9 个极小的 `.d`(哈希元数据不匹配，~0)。
- deps 空间构成：**测试/可执行二进制 843 个 = 90.25 GiB** + **对应的 843 个 `.dSYM` = 130.73 GiB**（合计 **221 GiB，占 deps 94%**）；`.rlib` 1432 个 8.40 GiB；`.rmeta` 4626 个 5.43 GiB；`.dylib` 70 个 0.26 GiB；`.d` 5539 个 0.04 GiB。
- 原因不是"依赖缓存自然很大"或"多个工具链/未知文件"：项目固定 **1.90.0**（`.fingerprint` 5786 个 JSON 的 rustc 值全部相同），rustflags 唯一；而是 **482 个测试/bin 目标 × 每个目标 1~6 个元数据哈希变体（281 种 feature 组合、239 种 profile 哈希）**；每个变体保留一套 200–350 MiB 的可执行文件与同尺寸 dSYM（链接 500+ crate 依赖图（Cargo.lock 共 850 个 `[[package]]` 条目，含多平台/多版本），dev profile `line-tables-only` debug 信息）。Cargo 不会在元数据哈希变化时删除旧哈希产物，target 自 12-27 18:07 重建后两天内堆到 305 GiB。
- R2.2-B 新增**按构建单元精细清理**：5,781 个已验证单元可清理 **232.79 GiB**（est. reclaimable，含 2.96 GiB 与 incremental 共享的硬链接份额不重复计入），**未归属文件 111 个 / 247 MiB 与受保护内容保持不动**；3 个 Swift 构建输出目录（含目录内相对符号链接）随构建脚单元清理（0.27 GiB）。
- 真实用户目录**零删除**。本轮仅执行只读扫描；所有真实删除/重建均在 `/tmp` 隔离测试。

## 2. 目录级一次分配统计（debug profile，2026-12-29 07:32）

| 顶层 | 条目数(含嵌套) | 去重后分配 | 逻辑大小 | 说明 |
|---|---:|---:|---:|---|
| deps | 20,120 | 235.35 GiB | 235.29 GiB | 见 §3 |
| incremental | 173,472 | 70.52 GiB | 70.39 GiB | 3,664 个 session；含 150,756 个 `.o` |
| examples | 96 | 0.94 GiB | 0.94 GiB | 61 文件；当前版本仅统计不清理 |
| build | 3,571 | 0.55 GiB | 0.55 GiB | 230 个 `<pkg>-<hash>` 目录（全部哈希命中 `.fingerprint`） |
| .fingerprint | 29,024 | 0.09 GiB | 0.01 GiB | 6,064 个单元目录（267 个空目录） |
| profile 根文件 | 16 | 0.45 GiB | 0.45 GiB | `leveler` 355.5 MiB、`leveler-computer-use` 93.8 MiB、`libxtask.rlib` 10 MiB、`xtask` 3.9 MiB、`.d` 3 个、`.dSYM` 3 个符号链接（→deps，保留） |
| **合计** | 207,306 文件 / 11 符号链接 | **304.98 GiB** | 307.64 GiB | 与 `du -sk` 304.93 GiB 一致 |

硬链接关系：deps ↔ incremental 共享 881 个 inode（deps 侧 2.94 GiB / 2.96 GB），目标整体去重已一次性扣除。`dogfood/` 为普通文本输出目录，不是 Cargo profile。

## 3. deps 分解（2026-12-29 07:32 审计）

| 类别 | 数量 | 分配 | 说明 |
|---|---:|---:|---|
| `.dSYM` 目录（哈希+目标名命中 `.fingerprint` 单元） | 843 | 130.73 GiB | 每可执行文件一个；内部结构 `Contents/{Info.plist,Resources/DWARF/<stem>,Resources/Relocations/aarch64/<stem>.yml}` |
| 可执行文件（无扩展名，测试/bin） | 843 | 90.25 GiB | 482 个目标名；282 个目标有 1 个以上哈希变体 |
| `.rlib` | 1,432 | 8.40 GiB | 库单元；多 feature 变体 |
| `.rmeta` | 4,626 | 5.43 GiB | 643 个目标 `.rlib/.rmeta` 成对/仅 rmeta（check 产物） |
| `.dylib`（proc-macro） | 70 | 0.26 GiB | |
| `.d` dep-info | 5,539 | 0.04 GiB | |
| 未归属（`cua_driver_sdk.*` 4 + 9 个极小 `.d`） | 13 | 0.24 GiB | 保留/保护 |
| **合计** | 13,368 top-level (+6,752 嵌套) | **235.35 GiB** | |

### 占用最大的目标（可执行 + dSYM 变体合计）

| 目标 | 分配 | 可执行数 | 哈希变体 |
|---|---:|---:|---:|
| leveler（`leveler-cli` bin） | 4.9 GiB | 6 | 20 组文件 |
| leveler_app | 3.05 GiB | 2 | 31 哈希（含 lib 变体） |
| leveler_tui | 1.64 GiB | 3 | 24 |
| reconnect_round_identity | 1.64 GiB | 5 | 15 |
| web_search_deepseek_real | 1.60 GiB | 3 | 11 |

单个最大文件：`leveler-40f515a391836332` 355.8 MiB；其 dSYM 496.6 MiB。匹配的 `.fingerprint/leveler-cli-40f515a391836332` 只有 `bin-leveler` 等 4 个文件（~1 KB）——一个 1 KB 指纹目录对应 ~850 MiB 产物。

### 库/依赖变体

`.fingerprint` 6,064 候选单元（JSON 均有 `lib-/bin-/test-/integration-test-/example-/run-build-script-…` 标记文件）：281 种不同 feature 集合、239 种 profile 哈希、5786 个 JSON 的 rustc 全为同一 1.90.0 值、rustflags 唯一。多哈希最显著：`leveler_client_protocol` 31 个哈希 1.08 GiB、`leveler_app` 27 个 1.63 GiB、`objc2_app_kit` 9 个 1.13 GiB、`tokio` 19 个 335 MiB。

## 4. 关于 10 个问题的直接回答

1. 真实占用：target 304.93 GiB（du），debug profile 304.98 GiB（Core 审计；build 307.01 GiB 的 Core 统计略高，因采样时刻不同且其他 Agent 正在构建）。
2. 产物类型：见 §2/§3。
3. 为什么 deps >200 GiB：测试/bin 可执行文件 + .dSYM 对占 94%（221 GiB），每个链接 500+ crate；再有 1~6 个哈希变体重复保留。
4. 哪些 crate/模式产生：主要是 workspace 的 482 个 test/bin 目标；每个 integration test 独立链接完整依赖图。依赖库多 feature 变体（`leveler_*` 自身 + `tokio/reqwest/objc2_*` 等）。
5. 长期遗留：有——旧元数据哈希变体不会被 Cargo 清理（如 `leveler` 6 套）；`.fingerprint` 中 267 个空目录为中断/遗留；`examples/` 旧哈希 `.d`（不在 fp）等。但当前 target 整体只存在了 ~1.5 天（最早 mtime 12-27 18:07）。
6. 同依赖多版本：Cargo.lock 静态解析可证 503 包依赖图；`deps` 中同名 crate 多哈希（上述 935 个库名 >1 哈希）主要来自不同 feature 集/被依赖图元数据变化，而非同一版本重复（无多工具链证据）。
7. 不同 feature/选项/工具链：feature：281 种集合；profile：239 种 profile 哈希；工具链：仅 1.90.0 一种；rustflags 唯一。
8. 大量测试二进制/调试符号：是。843 可执行 + 843 dSYM；单测试平均 ~262 MiB 对。
9. 本地 SDK/FFI/Swift：`build/` 中 3 个目录含 `out/swift-build/release -> out/Products/Release`（目录内相对符号链接，SwiftPM 产物约 274 MiB）；`deps/cua_driver_sdk.*` 未哈希输出 0.24 GiB；无其他 Native SDK 目录。
10. 人工复制候选程序：`profile` 根 `leveler`、`leveler-computer-use`、`xtask` 为最终/候选二进制（0.45 GiB，始终保护）；`examples/` 有未哈希裸示例二进制（10 个裸示例二进制共 560.3 MiB，保留）。
11. 可确认 Cargo 生成：deps 235.10 GiB（指纹哈希+目标名；对象头/CGU 标识校验）+ `.fingerprint` 0.09 + build 0.55。
12. 缺少归属证据：deps 0.24 GiB（未哈希 4 条 + 9 个极小 `.d`）+ `.fingerprint` 94 个（~1 MiB 量级，容量 696 KiB）+ 空目录。
13. 必须长期保护：最终二进制 0.45 GiB；`examples/` 0.94 GiB（本轮未开放）；未哈希 cua 输出 0.24 GiB；当前增量会话中 16 个 `dep-graph.part.bin` working session（~1 GiB 级，R2.1 口径）。
14. 不删未知也能独立清理：是——5,781 个构建单元（232.79 GiB）+ incremental 可清理单元（66.74 GiB，本采样时刻）。
15. 减少未来增长（仅建议，不改 CodeLeveler）：对测试二进制启用 `split-debuginfo`/关闭 dev test debuginfo 或用更小 profile；减少 feature 组合爆炸（281 种 feature 集）；定期清理旧元数据哈希产物（如 `cargo sweep` 或本产品构建单元清理）；大量 integration test 链接整图可考虑合并测试目标。

## 5. 增长归因（R2 → R2.1 → R2.2，历史数字 vs 本轮实测）

| 指标 | R2 报告 | R2.1 快照4 (00:55:45) | R2.2 采样 (07:32/07:55) |
|---|---:|---:|---:|
| 项目总占用（~Develop/app） | 181.30 GiB | 387.19 GiB | 未全量重扫（D 阶段） |
| 构建产物 | 156.90 GiB | 361.81 GiB | — |
| Rust Incremental（可清理） | 26.18 GiB | 91.06 GiB | 仅 CodeLeveler 66.74 GiB（增长中） |
| Rust Profile bundle（可清理） | 24.53 GiB | 2.75 GiB | 按单元：CodeLeveler 232.79 GiB + src-tauri 15.14 GiB（+其它） |
| CodeLeveler target | ~161 GiB（R2 报告） | 301.68 GiB build | 304.93 GiB du / 307.01 build |

增长因素（严格区分证据等级）：

| 增长因素 | 实际证据 | 涉及空间 | 可信度 | 产品可解决性 |
|---|---|---:|---|---|
| target 重建 + 全量测试构建 | 目标内最早 mtime 为 12-27 18:07；全部文件均为之后；843 可执行+843 dSYM 存在 | 221 GiB deps | 文件元数据直接支持 | 可（构建单元清理/建议改 profile） |
| 测试/bin 目标的元数据哈希变体累积 | 843 可执行 / 482 目标；282 目标 >1 哈希；fp JSON 281 feature 集、239 profile 哈希 | 约 60–80 GiB（多变体部分） | 直接证据（名称/指纹） | 可（按单元清理） |
| 依赖库多 feature/配置变体 | 935 库名多哈希，max 31（`leveler_client_protocol`） | rlib+rmeta 13.8 GiB 中多数 | 直接证据 | 可 |
| 外部 Agent 并发构建继续写入 | 07:32→07:5x deps/incremental 血量增长；mtime 07 时段 51.6 GiB 重写；R2.1 报告 CodeLeveler 构建锁在 00:55 前占用 | 持续变动 | 直接/推断 | 仅能工具化清理 |
| 多工具链/多 RUSTFLAGS | fp JSON：单一 rustc(1.90.0)、单一 rustflags | 0 | 直接证据（否） | — |
| Swift/Native 输出 | build/ 3 个 swift 目录 274 MiB；`cua_driver_sdk.*` 0.24 GiB | 0.5 GiB | 直接证据 | Swift 目录可随构建单元；cua 未哈希输出保留 |
| 未知/用户文件 | 0.24 GiB deps 未归属 + 少量空指纹目录 | <1 GiB | 直接证据 | 保留（不清理） |

**无法从文件元数据确认**的部分：具体是哪个 Agent/哪条命令触发每次全量测试构建（未读取任何聊天/Session 日志；仅 mtime 与构建锁快照）。R2→R2.1 的 +204.91 GiB 中，可证的是 target 生命周期重建 + 多轮测试构建；不能把全部增量归为"某一次编译"。