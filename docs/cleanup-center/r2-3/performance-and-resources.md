# 性能、内存与资源

## A/B（真实开发目录只读，release core probe，5 对交错样本）

| 指标 | baseline | candidate | 变化 |
|---|---:|---:|---:|
| 完整扫描 wall (s) | min30.29 / median31.16 / max32.86 / mean31.38 | min25.47 / median26.89 / max28.24 / mean26.80 | mean −14.6% |
| 构建产物分析 (ms) | min13139 / median13362 / max13583 / mean13382.6 | min7061 / median7132 / max9729 / mean7652.6 | mean −42.8% |
| 峰值 RSS (MiB) | min443.58 / median452.84 / max457.11 / mean451.6 | min255.34 / median269.38 / max272.27 / mean265.1 | mean −41.3% |
| 进程 CPU (user+sys s) | mean ≈64.6 | mean ≈59.6 | −7.7% |

- 5/5 配对有效；pair4 candidate 分析 9729ms 为异常偏高样本（保留原始值，不剔除）。根因：profile 采样显示 `build_profile_units` 活跃 CGU 的 `fs::read` 全量读 + `windows().any()` O(n×m) memcmp 占分析尾段绝大多数样本；改为 SWAR 首字节查找 + 256KiB 流式有界读取（取消感知、fd 身份前后复核），并减少 policy 路径分配/clone。
- 历史对比：R2 未测；R2.1 56–61s；R2.2 91.7s（分析 65s）。R2.3 release core 26.8s mean。Desktop 最终 debug `.app` 真实目录+3 lab roots 后端 totalMs 61524ms / UI 1m2s（metadata 22.96s、analysis 20.79s、sizing 9.85s、discovery 1.69s、worktrees 4.23s）；debug 运行时开销 + 额外 56 个 lab 项目，超 60s 目标，见 final-gates。

## 其他数据集与资源

| 数据集 | 结果 |
|---|---|
| Small（1 项目） | 0.043s，RSS 15.0MB，165 entries sized |
| Medium（7 项目） | 0.086s，RSS 16.2MB，806 entries |
| Large（root-b 清理前） | warm 2.967s，RSS 49.3MB，68,924 entries；cold-ish 6.2s |
| Million（1,000,003 文件/1002 目录，约 4GB 真实分配） | 11.27s，峰值 RSS 262,324,224 B = 250.2MiB，entries_sized 1,001,005，sizing 5.60s / analysis 5.65s；≤300MiB 目标达成 |
| Repeated（root-a 10 次） | 总 7.79s，单次 0.743–0.759s，RSS 64,995,328 B，totals 稳定 244,813,824 B，无持续增长 |
| Scan cancel | UI 取消后状态 Cancelled/只读过期；取消后无残留扫描进程/锁 |
| 快照恢复 | 最终二进制：进程到窗口 0.60s（首次）/0.75s（重启）、AX 就绪 1.41s、点击清理中心到恢复快照 1.00s；≤1s 端到端 UI 达标 |
| 局部刷新 | root2 刷新：snapshot refreshDurationMs=13ms（scope root，包含 worktrees 12ms），UI 轮询到达确认 1.32s；≤3s 达标 |
| 大规模 UI 计划 | 1709 项计划生成 7.89–9.72s，apply 后 dialog 3443 texts 可读；执行后端 10.6s，UI 最终结果 19.5s（含 AX 抓取 1709 行） |
| Desktop 资源 | 计划大列表时 debug app RSS 339,648 KB；Scan 1709 项之前/后无子进程泄漏；未完成 WKWebView 独立进程 CPU/RSS 分项采样与 30 分钟长期驻留 → 资源门禁 PARTIAL |

## 优化实现摘要

- `rustunits.rs`：流式 CGU 校验（256KiB chunk + overlap，cancel，fd/lstat），移除 512MiB 上限；`fill_buffer`、`macho_filetype`、`elf_etype`、`artifact_content_matches`、`validate_fp_json`、`read_verified_prefix`；build 顶层布局校验；dSYM 内容校验；ProfileUnitBuild residual 记账；roots move 免 clone。
- `rustmod.rs`/`scan.rs`/`protection.rs`：快照消费、display_view 仅序列化字段、policy 免分配比较、严格 full coverage 与 profile_general_safe。
- `manager.rs`：persist/restore 去二次 clone；`ScanPartialEvent::ProjectReady(Box<Project>)`；性能样本保存在 `evidence/performance/ab/`。
