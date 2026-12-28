# 性能专项方案（Performance Plan）

> 原则：**没有真实测量的数据必须标注为目标值/估算/未测**。R0 仅完成 V5 小样本实测（`validation/feasibility-results.md` V5）；其余为计划与目标，不是结论。

## 1. 已测基线（R0，仅本机暖缓存合成目录）

| 项 | 实测 | 条件 |
| --- | --- | --- |
| Rust `walkdir` 级遍历（自写 std walker 对照）10 万文件 | ~218–223 ms（~45–46 万 entries/s），峰值 RSS ~2.0 MB | 500 目录 × 200 个小文件（64B），APFS 本地卷，M4 Max；`read_dir`+`lstat` |
| 同上仅 `read_dir + file_type`（无 lstat） | 47 ms | V5 |
| Python scandir 对照 | 274–492 ms，13 MB RSS | V5 |
| `find`/`du` 对照 | ~270–300 ms | V5 |
| Cargo metadata（小型 workspace） | 未计时（V2 功能验证） | R1 基准补充 |
| `flock` 构建中检测 | 构建期间 EWOULDBLOCK（errno 35），结束可获取；开销可忽略 | V2 |

> V5 **不代表**深目录、百万文件、冷缓存、外置盘、网络卷、真实 Cargo target（大文件/硬链接）表现；未对 walkdir/jwalk 做基准对比（不声称某库最快）。

## 2. 目标场景矩阵与验收指标（目标值，未测）

| 场景（合成/可清理样本） | 规模 | 首次扫描时间目标 | 首个可见结果目标 | 内存增量目标 | 取消响应目标 | 备注 |
| --- | --- | --- | --- | --- | --- | --- |
| S1 小规模 | 1 万文件 | ≤ 0.5 s | ≤ 100 ms | ≤ 20 MB | ≤ 100 ms | 合成 500 目录×20 |
| S2 中规模 | 10 万文件 | ≤ 1.5 s | ≤ 100 ms | ≤ 30 MB | ≤ 200 ms | 合成 1000×100 |
| S3 大规模 | 100 万文件 | ≤ 10 s（本地 SSD 暖/冷分开记） | ≤ 200 ms | ≤ 150 MB | ≤ 500 ms | 合成 10000×100；磁盘空间允许时执行（≥8GB 空闲且 <2% 卷） |
| S4 大量小文件 | 20 万 × 0 字节 | ≤ 3 s | ≤ 200 ms | ≤ 30 MB | ≤ 200 ms | 目录项密集（APFS 单目录大时显著变慢） |
| S5 深层目录 | 深度 80、1 万文件 | ≤ 1 s | ≤ 200 ms | ≤ 20 MB | ≤ 200 ms | 贴近 PATH_MAX |
| S6 多个 Rust Workspace | 3 个 × 100 crate（真实 cargo build 产物，合成源码） | 全量扫描 ≤ 5 s；Rust 检测 ≤ 3 s | ≤ 500 ms | ≤ 80 MB | ≤ 500 ms | 真实 `cargo build` 生成 target（std-only/小依赖，避免网络） |
| S7 多 Worktree | 1 仓库 10 个 linked worktree | Worktree 列表 ≤ 2 s（git 子进程 N 次） | — | ≤ 30 MB | ≤ 500 ms | 每 worktree status/integration 超时 2–5s 保护；缓存 metadata |
| S8 大型 node_modules | 真实 pnpm/npm install（离线可用的合成包？或复制的公开小包集合；需网络则仅在有网环境） | ≤ 5 s（含 hardlink inode 去重） | ≤ 200 ms | ≤ 50 MB | ≤ 500 ms | pnpm 硬链接释放口径正确性优先于速度 |
| S9 大型 target | 真实项目 target 1–3 GB（在临时副本构建） | ≤ 5 s | — | ≤ 50 MB | ≤ 500 ms | `incremental` 大量小文件密集 |
| S10 大型单文件 | 1 × 20 GB sparse/真实（sparse 模拟不占盘） | ≤ 1 s（只 stat） | — | ≤ 5 MB | — | 重复文件阶段读哈希另测（限速/可取消） |
| S11 权限拒绝目录 | 200 个 EACCES 子目录 | 无显著退化（≤ +10%） | — | — | — | 错误计数上限采样 ≤50 |
| S12 外置磁盘 | 外置 USB/APFS（若可用） | 记录实测，不设目标 | — | — | — | R1 只读分析；未测 |
| S13 高延迟挂载 | 网络卷（只读，可选） | 不设目标；必须可取消、超时不卡 UI | — | — | ≤ 1 s（协作取消，不可中断 syscall 除外） | R1 不自动清理；R5 评估 |

## 3. 其余指标

| 指标 | 目标（未测除非注明） | 测量方法 |
| --- | --- | --- |
| 重复扫描（同根/同选项 60s 内） | 复用内存结果 ≈ 0 ms；跨会话重扫 ≤ 首次 | 日志计时 |
| 内存峰值（桌面进程整体） | 扫描期间增量 ≤ 150 MB（S3）；计划/结果缓存 ≤ 30 MB | `/usr/bin/time -l` 对测试二进制；桌面用现有 diagnostics/采样（R1 可临时 `ps` 采样） |
| CPU 峰值 | 单核 ≤ 100%（R1 顺序遍历）；多根 ≤ 2 核 | `ps`/`top` 采样 |
| 磁盘 I/O | 扫描仅元数据读取；不读文件内容（重复文件阶段除外，R5 单独测） | iostat/时间 |
| 文件句柄 | 稳态 ≤ 64 个打开 fd（walkdir 每层目录 1 个）；执行 fd 链深度 ≤ 路径深度（缓存父 fd 避免同时持有整链，R1 实现注意） | `lsof -p` 采样 |
| 进度更新频率 | ≤ 10 次/秒（100 ms 节流），单事件 < 2 KB | 事件计数/大小断言 |
| UI 流畅度 | 扫描/执行期间主线程不阻塞（输入/切换 tab 响应 < 100 ms）；长列表渲染 ≤ 200 行/页 + 虚拟滚动阈值 | Playwright/人工 + React Profiler |
| 规则单条成本 | 路径规则匹配 O(1) 级哈希/前缀判断；单条 ≤ 1 µs（估算，未测）；1 万候选匹配 ≤ 50 ms（目标） | criterion 或计时测试（R1 可选） |
| 重复遍历次数 | 一次扫描每个根遍历 1 次（collector fan-out）；开发项目发现不重复遍历（合并 root）；Worktree 的 git 子进程：每 worktree 常规 4–6 次（可缓存合并） | 计数器/集成测试断言 |
| 元数据查询次数 | 目录用 d_type（不 lstat 目录）；普通文件 lstat 1 次；不重复 stat 同一路径（候选复核再 stat 属必要） | walker 计数（测试） |
| 结果序列化成本 | IPC 单页 ≤ 200 行 ≤ 50 KB；事件不含路径；避免 `bindings` JSON 巨大对象 | 计时/大小测试 |
| 历史持久化成本 | 每次清理 1 条 history + ≤500 items insert（事务）≤ 50 ms（目标） | 计时测试 |

## 4. 测量方法（R1 执行，可复现）

- 合成器：`crates/muxlayer-cleanup/tests/bench/`（不提交到产品 `tests` 计费；用 `--ignored` 标记或单独 `cargo xtask`? 简单：`examples/r0_perf.rs`/ignored 测试，只在开发者手动运行；数据生成在系统临时目录，验证路径前缀 + 磁盘余量检查（≥8 GB 空闲、使用前确认创建）。数据生成后在 finally 中清理。
- 真实规模样本仅在用户授权/CI 专用机器上运行；R0 不触碰真实用户项目。
- 采集：每次运行记录 3 次取中位数；冷缓存用 `purge`? macOS 无 purge（R0 不请求 sudo）→ 用「首次运行」近似，或读取大量数据后再测；标注缓存状态。
- 对比库（可选）：仅在 R5 评估 `jwalk`/`getattrlistbulk` 时做隔离基准（不早优化）。
- 回归门：R1 在 CI/本地 `scripts/test-cleanup-perf.sh`（新增，R1 任务）跑 S1/S2 断言时间上限 2× 目标；S3 手动/单独 job。

## 5. 优化取舍原则

1. 先正确后快：V5 显示 10 万文件亚秒级，不预先并行/索引。
2. 优化只做在测量确认瓶颈后：若 S3/S9 不达标再评估（a）按子目录并行、（b）macOS `getattrlistbulk`（Mole 技术）、（c）目录聚合缓存。
3. 内存优先于极限速度：流式聚合、候选上限、分页 IPC。
4. 不因性能牺牲安全：取消检查每 256 条（可调）保证响应；节流不丢关键状态（完成事件必发）。
5. 不在未测情况下宣称「最快/最优」。

## 6. 待测量清单（R0 结束时的空白）

- 1M 文件（S3）实机时间/内存；冷缓存影响；`walkdir` 与自写 std 遍历及 `jwalk` 对比；`getattrlistbulk` 收益；`cargo metadata` 多 workspace 耗时；`git` 子进程总耗时（10 worktree）；pnpm 硬链接扫描；`cargo build` 后真实 target 的元数据读取成本；桌面端 CPU/内存（Tauri 进程整体）；`test-ui-css` 与 RTL 测试耗时。以上均标 **未测**，进入 R1/R2/R5 的 `validation/real-world-acceptance.md` 实测任务。

## R0.1 性能补充（权威）

- 原型侧大数据实测（非真实磁盘性能）：100/500 项目、300 应用、100 Worktree 在 Chromium 下的渲染/筛选/全选/计划生成耗时记录于 `../../cleanup-center-r0-1/evidence/test-results/results-chromium-rest.json`（`timings`）；结论仅用于 UI 规模设计（正式产品需分页/虚拟化与后端流式结果，R1 T14 决策）。
- R1 性能验证重点：扫描首次可见时间/取消响应（100ms 目标）/内存峰值（不缓存全文件清单）/元数据查询次数/进度频率（≤10Hz）/执行持锁+fd 相对删除句柄；真实 Cargo 项目在临时目录测量；大目录 10 万/100 万文件按可用磁盘合成测试，不触碰用户真实目录。目标值仍非实测；R0 V5 10 万文件遍历数据仅作历史参考（不同实现/环境不可外推）。
- 取消/进度/错误压力：扫描中取消无残留事件；快速重复打开页面/离开清理页取消任务并释放资源；Tauri 事件丢失用 status 查询兜底。
