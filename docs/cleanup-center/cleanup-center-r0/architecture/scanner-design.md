# 统一扫描机制（Scanner Design）

> 依据：`validation/feasibility-results.md` V2/V3/V5、`research/kondo.md`（遍历/取消缺陷）、`research/agentdisk.md`（只读 git、硬链接口径）、`architecture/disk-accounting.md`。

## 1. 设计目标

1. 一个可复用的文件系统遍历底座，同时服务：智能清理、开发清理、磁盘分析、大文件、重复文件、Worktree/构建产物分析。避免「每个功能各遍历一次」。
2. 扫描**只读**：不修改 mtime/atime、不写索引、不触发下载、不跟随符号链接、不进入其他挂载卷（除非该卷被明确选中）。
3. 流式、有界内存、可取消、有进度、错误不吞、权限不足可解释。
4. 第一版**按需扫描**：不做持久全盘索引、不做 FSEvents 监听、不做增量扫描。理由：V5 实测 10 万小文件单次遍历 ~0.2–0.3s（本机暖缓存），且清理场景是低频用户主动操作；持久索引带来的权限、过期、隐私与磁盘开销不划算。

## 2. 核心模型：一次遍历，多收集器（Collector Fan-out）

```
ScanSession
  id, generation, profile, roots(规范化+合并), excludes, created_at, state
  ├─ Walker（每个根顺序遍历；多根最多 4 个并发 blocking 任务）
  ├─ Collector 列表（按本次 profile 注册，可多个）
  │    ├─ RuleMatchCollector     命中规则路径 → CleanupCandidate（路径/规则/大小/归属）
  │    ├─ AggregateCollector     目录聚合（磁盘分析：dir→{logical,alloc,count,children topK}）
  │    ├─ LargeFileCollector     阈值过滤 + 有界 TopN
  │    ├─ SizeGroupCollector     文件大小分桶（重复文件第一层：仅 ≥ min_size 的普通文件）
  │    ├─ ProjectCollector       项目标识/Worktree 发现（截断层深与目录）
  │    └─ (扩展预留)
  ├─ ScanProgress（节流 ~100ms：entries_seen, bytes_seen, current_root, errors, state）
  └─ ScanResult（只保留聚合与候选；不保留全量文件表）
```

- **快照复用改为「同一次遍历多收集器」**：不保存百万级 `Vec<Entry>`（估算 1M × ~200B ≈ 200MB+，不可接受）。需要文件明细的功能（重复文件、大文件列表）在遍历中就地产生**有界**候选集，之后按需二次查询（对候选再 stat/读取），不靠全量清单。
- 同一用户的连续操作（如智能清理后切到磁盘分析）：若根目录与选项一致且距上次扫描 ≤ 60s 且期间 MuxLayer 未执行清理/写入，可复用上一次的聚合结果（内存快照 `ScanSnapshot`，按 roots 指纹 + generation 索引）；任何清理执行会 `bump generation` 使旧快照失效。跨功能复用是优化，不是正确性前提。
- 扫描请求参数（`ScanRequest`）：

| 字段 | 说明 |
| --- | --- |
| `roots: Vec<PathBuf>` | 必须由用户明确选择（开发清理默认取用户配置的「开发根目录」列表，**绝不默认递归 `$HOME`**）；规范化后去重；一个根是另一个根的祖先时只保留祖先并合并 scope |
| `excludes: Vec<PathBuf>` | 用户保护路径 + 规则排除 + 系统默认排除（见 `security/protection-policy.md`） |
| `max_depth: Option<u32>` | 可选层深上限（大文件/磁盘分析可设） |
| `same_file_system: bool` | 是否限制在同一卷（`st_dev` 变化即跳过并记录 `mount_boundary`）；磁盘分析按卷扫描时 true |
| `follow_symlinks: false` | **恒为 false**，不可配置为 true |
| `include_hidden: true` | 默认包含隐藏文件（缓存/构建目录多为隐藏）；项目发现只对特定目录做隐藏判断 |
| `collectors: Profile` | `SmartCleanup` / `DeveloperScan` / `DiskUsage` / `LargeFiles` / `DuplicateCandidates` / `Custom` |
| `thresholds` | 大文件阈值、重复文件最小大小等 |

## 3. 遍历实现与依赖选择

| 方案 | 优点 | 缺点/风险 | 结论 |
| --- | --- | --- | --- |
| `walkdir` 2.x | 成熟稳定、`follow_links(false)` 默认、`same_file_system`、`max_depth`、`filter_entry`、错误逐项上报（`into_iter().filter_map(Result::ok)` 需自行统计）、纯安全代码 | 同步阻塞、单线程、按路径字符串操作（超长路径可能失败）、依赖 `same-file` | **R1 采用**（在 `spawn_blocking` 中运行，按根/按项目并发；MIT/Apache-2.0） |
| `std::fs::read_dir` 自研 | 零依赖、可控 | 需要自己处理 depth/excludes/错误/迭代器状态，重复造轮子 | 不采用（除非 walkdir 暴露缺口） |
| `jwalk` | rayon 并行遍历、性能潜力 | 额外依赖、并行一个根时收益未测、取消/错误语义需适配 | **暂不引入**；仅当 R5 实测 1M 文件冷扫描成为瓶颈时评估（需要基准数据） |
| `ignore` crate（walkdir + gitignore） | 忽略规则成熟 | **默认按 .gitignore 跳过文件**——对磁盘分析/清理是错误行为（会漏掉 node_modules/target）；与 Git 自身 `status --ignored` 判定可能不一致 | **扫描器不使用**；仅作为项目发现的候选忽略规则库在评估后决定是否使用（R2，`UNKNOWN` 是否引入） |
| 平台原生遍历（`fts(3)`/`getdirentriesattr`） | 理论最快 | unsafe / 平台专用 | 不采用（workspace `unsafe_code = "forbid"`；收益未测） |
| 现有仓库实现 | — | MuxLayer 目前无通用遍历工具（见能力复用矩阵） | 无 |

**实现要点**：
- `WalkDir::new(root).follow_links(false).same_file_system(opt)` + `filter_entry(|e| !is_excluded(e.path()))`（排除判断用规范化路径前缀，不靠字符串包含）。
- 用 `DirEntry::file_type()`（d_type，V5 实测比 lstat 快 ~4.6×）判断目录/文件/符号链接；仅对普通文件做 `symlink_metadata` 取 `size/blocks/nlink/dev/ino/mtime`。符号链接一律记录为 `Symlink` 且不跟随、不计可释放大小。
- 顶层目录用 `(dev, ino)` 去重防环（bind mount/hardlinked dir 等非常规情况），`Vec<(u64,u64)>` 简单 HashSet。
- 权限错误/IO 错误逐项收集到 `ScanErrors { counts_by_kind, samples[≤50], truncated }`；`PermissionDenied` 单独计数 → `incomplete=true`；**不把错误目录当空目录**（对比 kondo 的 `dir_size` 吞错为 0 的反面案例）。
- 读取非 UTF-8 文件名：内部一律用 `OsString/PathBuf`，展示用 `to_string_lossy()`（UI 标 `lossy`）；删除/恢复用原始字节路径（macOS APFS 允许任意字节除 `/` 与 NUL）。
- 超长路径：walkdir 基于路径字符串，单组件/累计接近 `PATH_MAX` 时 `read_dir` 可能 `ENAMETOOLONG` → 记录为 `other` 错误并展示，不静默；执行阶段删除用 dirfd 相对操作（见 `cleanup-execution.md`），避免同一限制。
- 取消：`Arc<AtomicBool>` + 每 256 条目检查一次；取消后返回 `Cancelled` 状态与已收集的部分结果（明确标 `partial`）；`spawn_blocking` 任务协作退出（不用 abort）。

## 4. 并行与资源限制

- 默认：**单个根内部顺序遍历**（R1 不做目录级并行，避免未测优化）；多个根（多个项目/卷）最多 **4 个**并发 `spawn_blocking`（全局 semaphore，避免多任务同时扫描把磁盘打满），用户可调 1–8。
- 同时只允许 **1 个活跃扫描任务**（`ScanManager` 单飞）：新扫描排队或要求先取消（UI 提供取消按钮）；清理执行中禁止启动扫描（或等待）。
- 进度事件节流：每 100ms 或每 2048 条发送一次 `cleanup://scan-progress`（只含聚合数字，无路径明细）。
- 内存上限：候选集上限可配置（大文件 TopN 默认 2000；重复候选仅在大小相同的组内保留最多 50 万条路径；超限时标记 `truncated` 并提示缩小范围）。
- 结果经 IPC 时只传摘要与分页（`cleanup_scan_items(scan_id, filter, sort, cursor, limit)`），单页 ≤ 200 行，避免一次序列化几十万条（对比现有网络中心大数据集经验：`src/pages/network/LargeDataset.test.tsx`、后端分页做法，见 `architecture/existing-muxlayer-audit.md`）。

## 5. 重复文件的扫描分层（概览，细节见 `product/large-and-duplicate-files.md`）

1. 首遍遍历：`SizeGroupCollector` 按 `st_size` 分桶（只处理普通文件、`size >= min_size`、非包目录内部、非保护路径、非硬链接重复 inode）；组内仅 1 个文件的丢弃（不保留明细）。
2. 对 ≥2 的组：按 `(dev, ino)` 去重（硬链接不是「重复文件」而是「同一文件的多个链接」，单列提示）；size 相同后，读首 4KiB + 尾 4KiB 做快速指纹（防大文件全读；可选抽样中段），过滤大部分不同内容。
3. 仍相同的组：流式读取做完整哈希（`sha2` 已在依赖树；用 `blake3`? 引入需评估；v1 复用 `sha2`），大文件分块（64KiB）避免整读内存；记录读取前后 `(size, mtime, ino)` 变化 → 扫描期间内容变化则标 `changed_during_scan`，不参与分组。
4. 结果按「组」展示，**每组强制保留至少一份**；同组内硬链接/克隆关系不删全部；执行前再次核验 (dev, ino, size, mtime, 内容摘要)。
5. 排除：`*.app`、`.photoslibrary`、`.git/objects`、`node_modules`/`target` 等开发目录默认不参与（避免把构建产物当用户重复文件；可通过高级选项开启）。

## 6. 扫描结果的失效与生命周期

| 事件 | 处理 |
| --- | --- |
| 60s TTL 到期 / 扫描根变化 / 选项变化 | 快照失效，重新遍历 |
| 任一清理执行成功（哪怕只删 1 项） | `bump generation`，所有旧计划失效、快照失效 |
| 用户手动刷新 | 强制新 generation 重扫 |
| 桌面关闭/离开页面 | 取消正在跑的扫描任务；不保留后台扫描（用户离开清理中心即释放资源，符合「关闭后完全释放资源」） |
| 应用退出 | 无后台进程残留（全部为进程内任务，无 daemon/helper） |

## 7. 明确不做（R1）

- 不做 FSEvents 增量监听（`UNKNOWN` 是否值得，R5 再评估）。
- 不做持久文件索引/数据库缓存全量条目。
- 不做权限提升绕过（遇到 TCC 拒绝即记录并展示）。
- 不做跨卷自动合并统计（每卷独立）。
- 不对网络卷/外置卷做写操作（R1 仅本地内部卷可清理）。

## R0.1 扫描修订（权威）

- **R1 扫描 profile**：仅 `dev`（用户配置开发根）——多根（默认 2 个示意；可添加/移除/排除）、项目发现（Rust 优先完整；Node/Go/Python/Swift 仅识别与占用统计、不可清理）、Rust metadata 发现（`cargo metadata --no-deps`，环境净化）、Worktree 只读 Git 查询；`disk-basic` 复用项目/Worktree 聚合统计（不另起全盘遍历）。
- **R1 不存在**：智能清理扫描（`$TMPDIR`/`~/Library/Logs` 等）、应用/容器扫描、全盘磁盘分析/大文件/重复文件、FSEvents/持久索引、独立守护进程；完整产品原型中相关扫描仅示意（不接真实磁盘）。
- **要求**：流式遍历 + 聚合不缓存完整文件清单（降低内存）；`walkdir` `follow_links(false)`、`same_file_system`、剪枝（`.git`/受保护/排除）；按根并发（默认 2，可配 1/2/4）；取消 100ms 响应；进度事件节流；权限拒绝计 `permission_denied` 且不中断；同一根同选项短时内存复用（代次失效）；不读文件内容；不执行任何项目脚本/hooks；不联网（cargo metadata --no-deps；git 只读本地）。
- **保留候选**：R1 扫描结果只代表扫描时刻快照，计划/执行前必须重新探测（目录身份、锁、metadata、保护）；未知/构建状态无法确认→保守阻止（见 `product/rust-cleanup.md` §4）。
- **R2+**：其他生态、Worktree 移除、精细清理；**R5** 全盘/可视化/大文件/重复文件（clone-id FFI 按 D11 评估）。
