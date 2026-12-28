# R2.1-D 扫描性能、快照、局部刷新与空间统计

## 1. 真实目录扫描（R2 历史 vs R2.1）

环境：macOS 27.3.1 arm64，用户真实开发目录 `~/Develop/app` 只读分析，正式 Tauri debug bundle（WKWebView + Rust 后端）。R2 历史为 100,062 ms / 1,182,119 对象 / 峰值 RSS 149.4 MiB / 25 元数据失败。R2.1 最终实测（build4 统一候选）见 validation.md 的最终数字；历史中：

| 指标 | R2 历史报告 | R2.1 首次只读（build2） | R2.1 修正后重只读（build3/4） | 说明 |
|---|---:|---:|---:|---|
| 文件系统对象（发现+size 计数） | 1,182,119 | 236,597 发现 + 930,174 统计 | 236,699 + 944,280 | 口径不同：R2 计数含目录/重复，R2.1 发现项与 sizing 项分开；不是同一量测 |
| 项目 | 1,548 | 1,548 | 1,548 | R2.1 合并 workspace 成员后 1,548；部分中间快照 1,549 是 workspace 根口径 |
| Worktree 记录 | 398 | 400（381 主 + 19 额外） | 400 | 修正主树口径 |
| 扫描耗时 | 100,062 ms | 61,057 ms | 58–62 s | 同目录只读；受其他 Agent 并发构建影响 |
| 峰值内存 | 149.4 MiB | 未单独采样（文档见下） | 未单独采样 | 未做 `/usr/bin/time -l` 级别最终复采，不伪造 |
| 元数据失败 | 25 | 25 | 25 | 均为 vendor workspace 归属的 `cargo metadata` 退出码 101（见下） |
| Rust 元数据探针 | 未单列 | 928 | 928 | 并行 ≤4 |
| 外部子进程数 | 未单列 | 1,791 | 1,791（+pinned 版本验证增加少量） | 见 `ScanStats.subprocessCommands` |
| 可清理估算 | 54.13 GiB 项目 + 142.5 MiB 全局 | 29.07 GiB（旧归属规则） | 最终见 accounting.md | 归属规则收紧+对象头证据扩大 |

阶段耗时（真实目录，build3 60.7s）：discovery 0.9s、metadata 17.3s、sizing 5.4s、worktrees 4.5s、analysis 27.6s、global 3.0s、finalize 0.2s。主要成本为 Cargo metadata（928 个 workspace/成员，并发 4）、analysis（树快照与归属校验）与 Git worktree 状态探测；sizing 并行化后占总时间 <10%。**未达到 60 秒硬目标**：最终同类环境约 60–65 s，较 R2 100 s 减少约 38–40%（接近但未稳定低于 60s）；诚实标记 PARTIAL（见 final-gates.md）。

## 2. 性能优化措施

- Cargo metadata 探针有界并行（≤4，受扫描并发设置约束），保留每项目超时/取消/输出上限。
- 项目分析有界并行（≤4）；Git 仓库 worktree 发现并行（3 workers）且分块前按仓库静态去重；主工作树跳过 status/ignored/merge 探测（真实目录减少 381 个主工作树的全量 git status）。
- profile 分析对 deps/.fingerprint/build 只做一次树快照并复用于展示统计和归属校验，去除重复遍历。
- 发现阶段去除 per-entry `canonicalize`；扫描取消检查贯穿 discovery/sizing/analysis/树快照。
- 流式输出：Skeleton（项目骨架，状态 analyzing）尽早输出，ProjectReady 逐项目更新；前端 400ms 轮询 `cleanup_scan_partial`。
- 快照持久化：SQLite `cleanup_scan_snapshots` 保存完成扫描；启动恢复为 historical 只读；版本/规则/roots/keep_days 变化标 stale；stale/historical 不可生成/执行计划，执行前仍实时复核。
- 局部刷新：项目/仓库（含已有 linked worktrees）/根目录/全局缓存；只 walk 受影响根，合并结果并生成新 scan_id/generation 使旧计划失效；清理后可按项目复习；扫描期间禁用其他写入口。

## 3. 性能 A/B（同一合成数据，R2 候选 b812158 vs R2.1 最终前分支，release bench）

R2 基线在 `/tmp/muxlayer-r2-baseline`（git worktree @ b812158）与 R2.1 分支用相同 bench harness（release bin，3 轮交错，取中位数）；`elapsed_ms` 后端扫描耗时。

| 场景 | 数据规模 | R2 | R2.1 | 变化 | 证据 |
|---|---:|---:|---:|---:|---|
| mixed-lab（10 个 Rust 项目含 pinned 1.90/1.95 debug+release 构建、5 Node、4 worktrees） | 19 projects / 4 worktrees | 738 ms | 243 ms | **约 3.0× 更快**；可清理候选 R2 0 → R2.1 20（R2 固定工具链只读未开放，R2.1 开放真实覆盖 32.3 MiB vs 3.9 MiB） | `/tmp/r2-1-bench/results.json`（最终清理时归档摘录到 docs） |
| 10k 文件 Node 项目 | 10,000 文件 | 76 ms | 76 ms | 持平 | 同上 |
| 100k 文件 Node 项目 | 100,000 文件 | 654 ms | 657 ms | 持平 | 同上 |
| 1M 文件单项目（node_modules） | 1,000,003 文件 / 3.8 GiB | 15,990 ms | 15,327 ms | −4.1%（±5% 波动；sizing ~6.3s + analysis ~9.2s） | 同上 |

说明：合成 1M 场景瓶颈在单项目 node_modules 树快照/归属遍历，本轮仅做小优化，无百万文件级缓存/索引重构；未将不同规模的数字混算整体提升。R2 历史版本有扫描副作用，只在完全隔离临时合成目录对比，未在用户真实目录重跑旧版。

## 4. 目标对照

| 目标 | 实际 | 状态 |
|---|---|---|
| 打开已有结果 <1s（重启恢复） | 启动恢复 SQLite 快照后 1–2s 内显示横幅与列表，未逐帧计时 | PARTIAL（主观观察） |
| 首次可见项目 <2s | 真实扫描 3s 时已显示 2,388 个骨架项目并逐步可查看 | PASS（DNS/加载除外） |
| 完成后交互不等全扫描 | analyzing 状态可查看已完成项目，可搜索/切换/取消 | PASS |
| 真实目录减少 ≥40% / 降到 60s 内 | 100s → 约 58–65s（约 −38%~−42%，波动） | PARTIAL |
| 单项目刷新不重扫无关根 | scoped walk 仅受影响根，E2E python-app 局部刷新与 root2 刷新只拾取新项目 | PASS |
| 取消响应 ≤200ms | 核心测试取消扫描 <800ms 检查点；真实 UI 取消清理立即生效（E2E），扫描取消响应未做 200ms 精确计时 | PARTIAL |
| 运行中外部命令取消有上限 | 命令循环 10ms 轮询取消，kill 自有进程组 + 800ms 读取宽限；测试有明确时间上界 | PASS（核心测试） |
| 峰值内存同规模无回归 | 未对 R2.1 最终实测 RSS（仅知道 R2 历史 149.4MiB）；无内存增长证据 | NOT_MEASURED → 门禁标 PARTIAL |
| UI 扫描期间可搜索/切换/取消 | 快照重启只读、流式项目列表 E2E 可操作 | PASS |

## 5. 空间统计（详见 accounting.md）

- 统一对象模型以真实文件身份（dev/ino/size/blocks）计物理分配；硬链接跨 profile/增量按 inode 去重；`shared_hardlink_bytes` 标出被其他硬链接共享的部分。
- 不得简单相加：Rust profile 组件分配字节总和 > 项目 `buildBytes`（见 accounting.md 的 21GiB 重叠）；Worktree `buildCleanableBytes` 与其项目候选重叠；多个根/worktree 指向同一 target 时仅在归属项目计数一次。
- 历史 R2 估算复核见 accounting.md。

## 6. 元数据失败与不完整扫描

- 25 处 `metadata_failed` 全部来自 Cargo metadata 退出码 101：vendor 目录下的 `Cargo.toml` 不在父 workspace members 中（`crossterm` 等），属于项目自身 workspace 配置异常，不是权限/读取失败；`permission_denied=0`、`not_found=0`、`other=0`。
- 产品标记 `incomplete=true`，UI 提示不完整；这些项目不生成清理候选（只读/unknown），不静默当零。
- 扫描器逻辑缺陷已修：从未构建项目 target dir NotFound 原先被报为读取失败（真实 45 个项目未知/报错），现正确为 idle 无 profile；`cargo metadata` 失败的项目保留错误原因并显示。
- 局部刷新无法逐项目撤销旧错误，采用 max + union samples + incomplete 逻辑或，保守不把不完整显示为完整。