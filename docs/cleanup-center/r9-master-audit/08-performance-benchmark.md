# 08 性能 Benchmark

## 1. 环境

| 项 | 值 |
|---|---|
| OS | macOS 26.6.2（Darwin 25.6.0, arm64） |
| CPU | Apple M3（8 逻辑核） |
| 内存 | 16 GiB |
| 磁盘 | APFS，容器 494.4 GB，卷 460 GiB（扫描时可用约 89 GiB） |
| 文件系统 | APFS（无本地 Time Machine 快照，`tmutil listlocalsnapshots /` 为空） |
| 工具链 | rustc/cargo 1.98.0；构建 profile：release（`opt-level=3`, LTO/单 codegen 仅原生 PoC；harness 默认 release） |
| 基线 Commit | `f5f870c`（R8 已合入 main） |
| 后台负载 | 正常桌面环境（未关闭应用/未清系统缓存/未重启） |
| 测试日期 | 2026-12-31 |

说明：本轮不做清系统缓存/重启/改系统配置，因此真实目录数据是**近似热缓存/有后台负载**；受控夹具首轮有一次冷启动抖动（如 997 ms vs 中位 110 ms），表中采用 3 次中位数并标注首轮最大值。禁止把 debug 构建数字当产品性能。

## 2. 受控夹具（`make_fixtures.py`，3 次，4 线程）

| 夹具 | 文件/目录 | std-serial 中位(min/max) | std-parallel | bulk-serial | bulk-parallel | 校验 |
|---|---:|---:|---:|---:|---:|---|
| many_small | 40,000 / 3,200 | 110 (107/869) ms | 37 ms | 66 ms | **24 ms** | 四实现一致 |
| wide | 20,000 / 0 | 33 (32/203) ms | 33 ms | 21 ms | **21 ms** | 一致 |
| deep | 500 / 100 | 4 (4/7) ms | 5 ms | 3 ms | **3 ms** | 一致 |
| node_modules_like | 9,000 / 301 | 19 (19/49) ms | 7 ms | 14 ms | **5 ms** | 一致 |
| rust_target_like | 9,600 / 246 | 20 (19/76) ms | 7 ms | 13 ms | **4 ms** | 一致 |
| os_semantics | 3 / 1 | <1 ms | <1 ms | <1 ms | <1 ms | allocated 16 KiB / logical 33.57 MB |

## 3. 真实目录对照矩阵

| 目录 | 文件/目录 | 空间（分配） | MuxLayer 扫描（release harness） | std-serial | std-parallel | bulk-serial | bulk-parallel | 准确性对账 |
|---|---:|---:|---:|---:|---:|---:|---:|---|
| 仓库 AgentGate | 76,293 / 7,250 | 67.9 GB | `accounting` 804 ms | 817 ms | 623 ms | 287 ms | 135 ms | 四实现+accounting 完全一致 |
| `~/Develop/app` | 630,637 / 64,141 | 122.15 GB | —（见开发扫描） | 19,262 ms | 5,327 ms | 14,730 ms | 3,896 ms | 四实现完全一致（2 errors） |
| HOME `/Users/<user>` | 2,380,976 / 378,749 | 241.57 GB（MuxLayer）/ 242.0 GB（PoC） | 磁盘扫描 **87.1 s** / RSS 115 MB | 109.8 s | 34.1 s | 98.7 s | **31.8 s** / RSS 48.5 MB | 差异 0.18%（并发变更/口径边界，见 14） |
| `/`（EntireMac 磁盘阶段） | 3,347,027 / 708,166 | 373.55 GB | 磁盘扫描 **101.2 s** / RSS 356 MB (`time -l`) / 282 MB (`getrusage`) | — | — | — | — | 快照记录 109,692 个 ≥256 KiB 文件，覆盖 295.1 GB |

## 4. MuxLayer 各阶段实测（真实 HOME / 开发目录）

| 阶段/模块 | 范围 | 耗时 | 关键计数 | 证据 |
|---|---|---:|---|---|
| 开发扫描全流程 | HOME（actual `/Users`，release harness，并发 2） | **60.7 s** | 1,306 项目 / 96 仓库 / 106 worktree / 569 Rust 候选 / 335 资产 / 1,175 子进程 | `stats` + `phaseLog` |
| ├ discovery | 同上 | 9.33 s | 683,018 项 | entriesDiscovered |
| ├ metadata（Rust 探针） | 同上 | 12.50 s | 635 Cargo.toml → 636 probes；6 失败 | metadataProbes |
| ├ sizing | 同上 | 12.52 s | entriesSized=1,142,877（逐项目二次遍历） | sizingMs |
| ├ worktree | 同上 | 1.66 s | 96 仓库/106 worktree | worktreesMs |
| ├ analysis | 同上 | 18.52 s | 资产树快照 + Python walk + Rust profile + git status | analysisMs |
| ├ global | 同上 | 2.33 s | 14 全局缓存项 | globalMs |
| └ finalize | 同上 | 7 ms | — | finalizeMs |
| 磁盘分析 | `/`（EntireMac 默认范围） | **101.2 s** | 3.50M 文件、707,913 目录、4,354,318 metadata lookup、286 权限错误 | `disk-scan` |
| 磁盘分析 | HOME（Home 范围） | **87.1 s** | 2.38M 文件、378,747 目录、2,918,609 metadata lookup、3 权限错误 | `disk-scan` |
| 智能清理 | HOME | **2.27 s**（+ app discovery 3.35 s） | 379 项、可选中 8.49 GB、默认 0（running_known=false 安全降级） | `smart-scan` |
| 应用发现 | HOME（`/Applications` 等，codesign 关闭） | 3.47 s | 78 应用、1 符号链接跳过 | `apps` |
| 残留扫描 | HOME | 1.19 s | 381 项、2 个 plist 解析警告 | `apps` |
| 重复文件 | `~/Develop/app`（直接遍历回退，min 4 MiB） | 6.03 s | 217,654 文件枚举 / 236,498 lookup / 4 组 / 9 文件 / 可回收估算 26.5 MB | `dupes-scan` |
| 大文件 | `~/Develop/app`（min 500 MiB） | 5.74 s | 217,654 文件 / 1 个匹配 | `large-scan` |
| 现有 R8 真实 HOME 桌面验收 | 整机全流程 | 365.8 s（R8 记录） | 与上述 harness 的“磁盘+开发+智能+应用”组合不完全同配置；R8 为完整 Desktop 协调器（顺序 5 阶段 + UI/IPC/轮询 + 可能不同构建配置） | `docs/cleanup-center/r8/09-real-home-readonly.md` |

> 注：R8 的 365.8 s 与本轮 harness 的分项不可直接相减当作单因（桌面构建 profile、每阶段 300 ms 轮询、前后端 JSON 序列化、应用刷新触发、磁盘+开发+智能+应用全部串行均参与）；但结构上磁盘阶段（87–101 s）+ 开发阶段（60.7 s）合计已 ~150–162 s，是最大两块。R8 桌面构建若为 debug 则会进一步放大（本轮未重新构建 Desktop 复核该差异，标记为 **SUSPECTED**）。

## 5. 耗时分项结论（/ 根磁盘扫描 101.2 s）

| 项目 | 数值 | 说明 |
|---|---:|---|
| 目录枚举 | 707,913 次 `read_dir` | 单线程递归 |
| 文件枚举 | 3,506,609 次（最终计数 3,347,027，差为该次遍历内去重/跳过） | 每文件 `symlink_metadata` |
| metadata 调用 | 4,354,318 次 | 含目录+文件+package 内部 |
| 用户 CPU | 3.19 s | 逻辑开销低 |
| 系统 CPU | 42.25 s | 系统调用/内核遍历主导（单线程 wall 101 s，不能并行使用多核） |
| 峰值 RSS | 356 MB（`time -l`；`getrusage` 读取时 282 MB） | DiskNode 480,151 + 快照目录 468,463 + 已遍历 inode 集合 |
| 权限错误 | 286 次（254 目录） | `/private/var` 等系统目录被计入权限错误并导致 `partial` |

## 6. 性能目标评估

| 目标 | 当前实测 | 状态 | 依据/说明 |
|---|---|---|---|
| 打开已有索引 ≤300 ms | 无索引；现有 SQLite 展示快照恢复文档称 1–2 s（R2，主观观察，未逐帧计时） | FAIL / 未证明 | 无文件级索引；重启共享快照丢失 |
| 页面切换 ≤200 ms | 未做帧级测量；前端全量单测通过 | NOT_MEASURED | 需要真实桌面 tracing |
| 扫描启动反馈 ≤200 ms | 启动后立即返回 job id，但 UI 首次进度事件依赖 discovery 进度回调节流（100 ms 节流）；真实 HOME 首次 Skeleton 在 discovery 完成后（9.33 s） | PARTIAL | `scan_with_observer` 只在 discovery 结束发出 Skeleton（`scan.rs:1230` 附近） |
| 首批有效结果 ≤3 s | 真实 HOME 9.33 s；`/` 全盘 discovery 未单测但 >9 s（3.5M 文件在 101 s 总扫描内） | FAIL | 需在发现阶段流式产出并限制初始范围 |
| 无变化重新检查 ≤3 s | 不支持（无索引/无 FSEvents/USN；每次全量） | FAIL | `incremental_refresh` 仅内存快照且 lstat 所有记录文件 |
| 常规增量刷新 ≤5 s | HOME 有 98,395 个 ≥256 KiB 记录文件 + 需要检测目录 mtime；实现逐个 lstat 记录文件，理论下限 ~数秒至数十秒，未实测 | NOT_MEASURED / 未达标 | 无事件日志；<256 KiB 文件不跟踪 |
| 取消反馈 ≤200 ms | 扫描取消标志每 256 项检查（`scan.rs:400` 左右）与逐目录检查；大目录 `read_dir` 内逐项检查但不保证 <200 ms；子进程 10 ms 轮询后 kill 进程组 | PARTIAL | 需要实测尾部延迟 |
| 当前开发目录完整扫描 ≤15 s | HOME 开发扫描 60.7 s；`~/Develop/app` 原生全量 3.9 s（不含 cargo/git/树快照） | FAIL | 需持久化+并行+减少 cargo 子进程/树快照 |
| 完整全盘性能目标 | `/` 磁盘 101.2 s；HOME 全流程 R8 365.8 s；优化后合理目标见 24 | 待 R9.1–R9.3 | 不承诺“秒级全盘” |

## 7. 无法保证/未验证项

- 冷缓存严格条件：未清系统缓存/重启，结果偏高估（尤其 IO 延迟被热缓存掩盖）。
- 多磁盘（外置/网络卷）性能、Windows 真机性能：无环境/未执行。
- 真实 Desktop 前端渲染/IPC 时间未用 profiler 采样；仅代码审计与后端 harness 测量。
- 45 万级目录 / 3.5M 文件的内存峰值在 `time -l` 与 `getrusage` 读数存在差异（356 MB vs 282 MB），按保守值 356 MB 披露。
