# R7.0 基线、现状审计与能力差距

## 1. 基线身份

| 项 | 值 |
|---|---|
| 实际仓库 | `$HOME/Develop/app/dengmengmian/MuxLayer`（任务文本中 AgentGate 为更名前名称，目录中无 AgentGate 仓库） |
| 初始本地 main | `ffe70993f081923cd1ad34f96ee2c57a42a58c75`，tree `ace8b2dcfa8ebd0f082f806a5234937c6cc2e0cf` |
| 历史 R2.3 基线 | `c3f85d8041d117239d104efe7627901195656be4`（为 main 祖先） |
| R3–Final 产品提交 | `3737609`(Core) `7bf1141`(Tauri) `4d3033f`(Frontend) `c32a7ce`(bindings) `6e24e7e` `ffe7099`(docs) |
| R7 分支 / worktree | `feature/cleanup-center-r7` / `$HOME/Develop/app/dengmengmian/MuxLayer-cleanup-r7` |
| 本轮未改动 | main 分支、其他 worktree、正式 `/Applications/MuxLayer.app`、正式用户 DB/WebKit/配置 |

## 2. R7.0 二十五问结论（基于源码与六份独立审计）

| # | 问题 | 结论 |
|---|---|---|
| 1 | 磁盘分析支持的根目录 | 旧实现默认 Home、单一 root 浏览；不支持统一 scope/卷组 |
| 2 | 大文件为什么需要指定目录 | 旧实现 `large` 要求显式 roots，拒绝无根扫描；未接入磁盘快照 |
| 3 | 重复文件是否支持全盘 | 不支持；旧 `dupes` 拒绝 `/` 且默认无根，且无共享快照 |
| 4 | 后端根目录白名单 | 旧实现基于字符串黑名单/前缀禁用（且 `validate_root` 在 canonicalize 之前，symlink 根可绕过） |
| 5 | 是否允许 `/` | 旧 large/dupes 禁止 `/`；disk 只按单一目录遍历，未按卷/挂载边界处理 |
| 6 | 前端路径限制 | 旧磁盘/大文件/重复文件页依赖前端选择目录与输入框，未向后端传递权威 scope |
| 7 | 卷枚举能力 | 旧仅有 `disk_volumes`/`volume_info`，分类与跳过原因不足 |
| 8 | 系统卷/数据卷/外接/网络区分 | APFS 同 `st_dev` 卷组/ firmlink 未可靠区分；网络/虚拟/Time Machine 未完整分类 |
| 9 | 多个独立扫描器 | disk / large / dupes / app / smart / dev 各自遍历，无共享元数据层 |
| 10 | 跨模块复用 | 无复用；每个模块重新枚举目录 |
| 11 | 重复遍历 | 是：三模块分别遍历；旧 disk 每目录预读两次；`path_size` 每次刷新全量重复遍历 |
| 12 | 不必要大型 IPC | 旧查询/轮询整快照 clone；图标全部走巨大 base64；列表/详情未分离 |
| 13 | 应用图标加载/释放 | 旧 `NSWorkspace.iconForFile` 全尺寸 1024×1024 TIFF/PNG 解码且无 autoreleasepool，每图标 ~70–158MB；前端无界缓存 |
| 14 | 应用关联文件采集 | 每次刷新同步 `path_size` + `codesign` + `mdls`；未按路径+版本缓存 |
| 15 | 内存统计准确性 | `ps -o rss=` 对主进程有效；历史 13.8/13.3GB 确系真实主进程 RSS，不是单位/采样错误；需区分主进程、WebKit 辅助进程与测试工具 |
| 16 | 操作是否修改文件/触发下载 | 旧 dupe 读取云占位文件可能触发下载；未检测 `SF_DATALESS`；扫描器未遵守挂载边界/排除 |
| 17 | 权限不足呈现 | 旧错误样本汇总，不区分普通权限/TCC/系统保护/云占位；任意错误易误归因 FDA |
| 18 | 取消是否真正停止 | 旧 disk 锁/克隆 + 轮询节拍，取消无法立即打断阻塞区；缺 fence 防旧任务覆盖 |
| 19 | 测试配置污染 | 旧测试只改数据目录环境变量，WebKit 仍写生产 bundle 路径；`match` 实验路径可进入设置/dev_roots/protections |
| 20 | 恢复与 DB 不一致 | 旧 `let _ =` 吞关键 DB 写失败、restore 无 `restoring` 两阶段、purge Err 停 `purging`、reconcile 失败只 eprintln、`policy_now` 失败回退空策略 |
| 21 | 恒真断言位置 | 审计 F 定位 3 处：`s_r5_disk.py:145`、`s_real_readonly.py:138`、`s_sfltool.py:158`，均为 `sc.check(..., True)`；另有死分支/空断言 |
| 22 | 未重放 R2.3 场景 | 审计 F 确认 36 ID 中仅部分（约 9 个）在 s_r23 冒烟/文档里重放，未完成完整 36 场景；历史“22 个”算术不准确，实际以定义表逐项核对 |
| 23 | Release 验收未完成原因 | Release R6-02 因 System Settings 抢焦点后无窗口/focus 恢复、固定 sleep 超时；R3–R6 其余完整矩阵未系统执行；仅 PERF-RELEASE/R6-01 部分完成 |
| 24 | 历史性能差异 | Core 微基准（同一内存小 fixture/直接 API）与 Release Desktop 端到端（IPC+序列化+渲染+测试 harness sleep）口径不同；Desktop 旧刷新 8.3s 由全量 `path_size`/串行 codesign/mdls 主导 |
| 25 | 扩展到数百万文件条件 | 旧 250k 节点上限会在真实 `/`（2.57M 文件、529k 目录）提前截断；无共享紧凑元数据/文件计数分离；需提高导航节点上限、包内聚合、实际文件计数与快照 >=256KB 记录 + 诚实覆盖报告，并控制进程内存 |

## 3. R7 已落地架构变更（对应能力）

| 能力 | 实现 |
|---|---|
| 统一范围 | `crates/muxlayer-cleanup/src/scope.rs`：`ScanScopeKind`（EntireMac 默认/Home/Volumes/Directories/Exclusions）、卷发现与分类、挂载表缓存、APFS 卷组/firmlink/伪路径边界、去重、fingerprint、排除合并；后端 `scope_api.rs` 校验与持久化 |
| 共享快照 | `snapshot.rs`：`SnapDir`/`SnapFile`（目录索引+文件名）、>=256 KiB 记录下限、隐藏/大文件/重复文件/包/git/Library/云占位标志、覆盖计数、权限分类、快照校验、增量刷新 |
| 单次遍历 | `disk.rs` 单次 `read_dir` + 单次 `symlink_metadata` 收集树与快照；挂载表+已访问 `(dev,ino)` 防重复；排除剪枝；软链不穿越；节点上限 1,000,000（原 250k 截断真实 `/`） |
| 跨模块复用 | `largej.rs`/`dupesj.rs` 优先 `reusable_snapshot` 派生结果（检查 fingerprint/generation/卷/权限/覆盖下限），失败时诚实显示原因并回退直接扫描 |
| 重复安全链 | 大小分组 → 首/中/尾采样指纹 → 完整 SHA-256 → 新增逐字节最终确认（1 MiB 缓冲、身份前后复核）→ 执行前复核保留副本与身份；硬链接分离；云占位跳过 |
| 取消/隔离 | `JobSlot` 单一进行中任务、`Arc` 不可变结果、取消标志与进度节流；Disk 查询不再持全局锁、不 clone 整树；新扫描开始释放旧结果与共享快照防双份大树 |
| 安全执行 | 非 UTF-8 路径拒绝、两阶段恢复 `restoring`、DB 写错误传播、`try_policy_now` 失败中止危险计划、reconcile 状态矩阵与测试 |
| 内存治理 | 图标 88pt 缩略图 + autoreleasepool + 串行 256 有界缓存；前端 LRU 256；App 缓存按路径+mtime+ino；Disk 新扫描前释放旧快照 |
| 验收工具 | 全部工具迁到 tracked `scripts/cleanup-acceptance/`；r3ui/r3win 由 .swift 源构建；R7 新增 scope/memory/perf/real 四个脚本；恒真断言修复、焦点恢复、test bundle id 与 sentinel |

## 4. 仍需如实披露的覆盖缺口

- R2.3 36 历史场景、R3–R6 完整 Debug/Release 历史矩阵、完整故障注入/负控自动化、完整深色/浅色/中英文/多窗口视觉矩阵未在最终候选全部重放，详见 `25-known-limitations.md` 与 `final-gates.json`。
- 本文件不把任何未执行历史项计为 PASS。


## Final 状态注记（2026-12-31）
本文件是 R7.0 开始时的历史基线审计记录（上表和二十五问保留原文）。当前状态由 `final-closure.md` 与 `final-gates.json` 覆盖：137 门禁中 132 PASS + 5 项合入/复验/清理/最终复核 pending（预合入），Cleanup 验收候选 `20e5afb0`（Debug `082c83ff…` / Release `22b4b6a4…`）与合并 main R1 后统一候选 `bfc417f0`（Debug `2489a12b…` / Release `184d7032…`）已完成全量证据与复验。
