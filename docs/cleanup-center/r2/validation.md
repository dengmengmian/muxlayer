# 真实验收与数据

## 1. 真实用户开发目录只读分析（R2-D）

范围：`~/Develop/app/` 与正式 Desktop 已配置开发根（本机实际扫描时以 `~/Develop/app/` 为主）。仅只读元数据/官方只读探测；未清理、未改仓库、未安装依赖、未 fetch、未读取密钥/正文。详细私人清单仅在本机忽略文件 `docs/dev/cleanup-center-r2/evidence/reports/real-user-scan.json`，不纳入 Git。

### 总体统计（本机实测）

| 指标 | 数值 |
|---|---:|
| 扫描条目/文件系统对象 | 1,182,119 |
| 发现项目 | 1,548 |
| Worktree（独立仓库） | 398（381 仓库） |
| 已知分配占用（项目，保守口径） | 194,658,471,936 B ≈ 181.3 GiB |
| 识别构建产物占用 | 168,443,367,424 B ≈ 156.9 GiB |
| 项目可清理保守估算 | 58,124,083,200 B ≈ 54.13 GiB（643 候选） |
| 全局命令行/树可清理估算 | 149,426,176 B ≈ 142.5 MiB |
| 项目+全局保守可清理合计 | 58,273,509,376 B ≈ 54.27 GiB |
| 扫描耗时 | 100,062 ms（release 扫描 harness） |
| 峰值 RSS | 156,647,424 B ≈ 149.4 MiB |
| 元数据读取失败 | 25 处（不可访问/竞争，未计入可清理） |

### 分生态统计（项目级，类别可重叠，已按对象去重避免 target 重复）

| 类别 | 项目/对象量 | 已知占用/可清理估算 | 受保护/无法判断 |
|---|---:|---:|---|
| Rust Incremental | 605 候选 | 28,109,918,208 B ≈ 26.18 GiB 可清理 | 仅已验证 Cargo 能力可清理 |
| Rust Profile bundle | 9 bundle | 26,336,415,744 B ≈ 24.53 GiB 可清理 | 共享/未知/非目标 profile 保留 |
| 其他 Rust 构建产物 | — | 含在构建占用内 | 未纳入自动清理（例如 Cargo 1.90 工具链固定项目约 14 个、合计约 105.3 GB 总占用中大部分构建产物；最大单一项目约 101.8 GB，保持只读） |
| Node.js node_modules | — | 2,978,091,008 B ≈ 2.77 GiB 可清理 | 不可确认归属/本地链接/保护内容阻止 |
| Node.js 项目缓存 | — | 699,658,240 B ≈ 667.2 MiB 可清理 | dist/build 等保留 |
| Go 全局 Build Cache | 1 | 139,583,488 B ≈ 133.1 MiB 可清理 | Module Cache/GOPATH 只读 |
| pip 全局 Cache | 1 | 9,842,688 B ≈ 9.4 MiB 可清理 | venv/系统 Python 不在全局命令内 |
| pnpm Store | 当前解析 Store 0 B；旧版本 sibling Store 253,050,880 B ≈ 241.3 MiB | 0（sibling 只读） | 版本不匹配/多版 Store 共享风险，仅统计 |
| Worktree | 398 | 总占用 122,038,857,728 B ≈ 113.7 GiB；构建产物 102,429,835,264 B ≈ 95.4 GiB（占大头，但多数受保护/只读） | 移除候选需同时满足集成与全部安全条件 |

### Worktree 真实分析

- 集成：unknown 323、integrated 67、unmerged 8（不 fetch，仅本地证据）。
- 状态：dirty 17、untracked 34、ignored 存在 50（其中受保护 ignored 45）、locked、detached 6、prunable 4、授权范围外 12（数字可能重叠）。
- 数据检查中满足“明确集成且干净”候选约 1 个（约 195,756,032 B ≈ 186.7 MiB），但扫描 harness 未注入 MuxLayer 活跃任务查询 sentinel，外部活动未知；该候选不计入默认批量，正式 Desktop 内需 active-state 检查通过后才可能推荐。

### 必须回答的真实价值问题

1. 真实开发目录占用：项目已知分配 ~181 GiB（逻辑/别名/共享/统计口径见下）。
2. 最大五类占用：Rust target/构建产物（incremental ~26 GiB + profile ~24.5 GiB + 其它受保护/旧工具链构建 ~大量）、Worktree 总目录（与项目重叠，不重复相加）、Node 依赖 ~2.8 GiB + Node 缓存 ~0.67 GiB、Go/pip 缓存 ~0.14 GiB、其他源码/配置/未知/受保护对象。
3. Rust 构建产物占用：全部构建占用 156.9 GiB；可自动清理估算约 50.7 GiB（26.18+24.53），其余主要受 Cargo 能力/工具链固定/共享/未知/只读边界保护。
4. R1 只能清理：已验证 Cargo incremental 28.11 GB（~26.18 GiB）。
5. R2 新增能力预计额外可清理：约 30.16 GB（profile 26.34 GB + Node 依赖/缓存 3.68 GB + 全局 Go/pip 0.15 GB），另有 1 个约 0.20 GB Worktree 待活跃状态确认；未包括受保护/未知对象。
6. 遗留 Worktree 总占用约 113.7 GiB（与内部项目重复统计，不能与项目 target 再相加）。
7. 明确符合移除条件（仅数据检查、未经活跃任务复核）：1 个候选，~186.7 MiB。
8. 其他语言依赖占用：Node ~2.98 GB、Node 缓存 ~0.70 GB；Go/pip ~0.15 GB；pnpm sibling store ~0.25 GB 只读。
9. 因保护策略无法清理：构建总占用中约 105+ GiB（含 1.90/工具链固定/共享/未知/候选保护等）未开放；Worktree 绝大多数因 ignored/dirty/未合并/unknown 活跃状态/外部卷/只读工具链等不能自动移除；具体无法精确归类部分标记 UNKNOWN，不估算夸大。
10. 重复统计：Worktree 总占用与其内部项目/构建产物重叠；本次表格中项目可清理与 Worktree 摘要未相加；共享 target/全局 Store/硬链接按保守口径（nlink>1 计 0 可回收，执行期按 live nlink 记账）；真实项目级占用与构建占用来自同一快照去重树统计，全局缓存另计。
11. 是否解决每天清理磁盘痛点：对 Rust 1.95 能力覆盖项目、Node 项目依赖/缓存、Go/pip 缓存可立即释放约 54 GiB 量级中的大部分；但真实目录中最大项目被 Cargo 1.90 工具链固定保护，Worktree 清理受 ignored/unknown 活跃状态限制，仍需人工判断；因此“明显缓解但不是全自动解决”。
12. 最大能力缺口：Cargo 1.90/固定工具链项目的只读边界、未知外部 Agent 活动检测（不新增权限前提下无法确认）、ignored 文件内容归类（无法区分可再生与唯一数据时一律阻止）、可选的 Yarn/uv/Swift/Xcode 实际清理与真实 Electron 项目实验。

真实用户目录只做了只读分析，本轮未清理其中任何文件；所有真实删除仅在 `/tmp/muxlayer-cleanup-center-r2-lab` 隔离环境执行。

## 2. R1 vs R2 对比（相同规则口径/隔离 lab，非历史二进制基准）

| 指标 | R1 能力 | R2 能力 | 变化 |
|---|---:|---:|---:|
| 隔离 lab 发现项目数 | 22（R2 扫描实测） | 22 | 持平 |
| Rust 可清理范围 | incremental | incremental + profile bundle + 其他生态 | 扩展 |
| 可清理构建产物 | incremental 28.11 GB（真实目录口径） | + profile 26.34 GB | +26.34 GB |
| 可执行清理生态数量 | 1（Rust incremental） | Rust / Git Worktree / Node / Go / Python / 全局 Go·pip·pnpm prune·Electron 缓存 | +多生态 |
| Worktree 移除能力 | 无 | 安全移除 + prune + 保留分支 | 新增 |
| 真实目录预计可释放 | 28.11 GB | 58.27 GB（含全局 +149 MB；不含 Worktree 待确认 0.20 GB） | +30.16 GB |
| 真实 lab 实际释放测试空间 | R1 历史证据（非本轮重跑） | 各生态隔离清理并重建/恢复通过（见下） | 真实执行扩大 |
| 取消响应 | 外部命令不可及时取消 | 自有进程组取消/超时/输出上限，实机取消大批清理 0 删除并记录 | 改进 |
| 数据安全负控 | R1 基线 | 扩展 R2 负控 + 审计修复（Electron symlink、命令缓存保护、Worktree exclusion/prune、进程组等） | 加强 |

说明：真实用户目录 R1 数字为 R1 规则范围回放估算；未运行 R1 历史二进制做真实性能对比，亦未清理真实项目。

## 3. 真实清理/恢复（隔离 lab）

| 生态 | 对象 | 清理前 | 实际处理 | 清理后验证 | 重建/恢复 |
|---|---|---:|---:|---|---|
| Rust | lab 真实 Cargo 项目 incremental + profile（完整模式 9 项） | 实测量保存在日志 | 删除经快照/结构验证 bundle | 候选二进制、源文件、Cargo.toml/lock 完整，剩余文件复核 | `cargo build`、`cargo test`、运行程序成功 |
| Node | 临时项目 node_modules + `.next/cache` | 实测量 | 清 node_modules/缓存 | package.json/lock/源码完整；外链目标未动 | 隔离 npm 缓存离线 `npm install` 成功并运行测试 |
| Python | .venv + __pycache__ | 实测量 | 清理确认 venv 与对应源 pycache；唯一字节码保留 | 系统 Python/真实环境未动 | 重建 venv、安装依赖并运行程序成功 |
| Go | 隔离 GOCACHE 67 MB | 67 MB | `go clean -cache` | GOMODCACHE/GOPATH/bin 未动 | 缓存缩至 ~8 KB，重新 build/test/run 成功 |
| Git Worktree | 真实已合并 worktree 2 个 + 批量 + prune | 真实目录大小 | `git worktree remove`/prune | 目录不存在、注册正确、分支存在且 HEAD 一致、其他工作树/主仓库未变 | 无需恢复，分支可重新 checkout |
| 全局缓存 | Electron/Go/pip/pnpm 隔离缓存/Store | 测试/隔离统计 | tree/official command（隔离配置） | 路径校验、workspace 内确认、测试通过 | 工具重建/重新下载 |

以上均为隔离临时项目；未在真实用户项目执行清理。

## 4. 正式 Desktop E2E（macOS Tauri WKWebView）

- 正式 `.app`（隔离数据目录 ID `com.mengmian.agentgate.cleanup-r2-lab`，隔离 HOME）真实启动；WKWebView 内容通过 AX 与截图核验。
- E2E-01 多根目录/多项目：原生 NSOpenPanel 选择真实 lab 目录添加，扫描 22 项目，多生态/排序/筛选/统计正常。
- E2E-02/03/04 Rust：真实构建后轻量清理、深度 Profile 清理（9 项）、模式切换/选择/计划/执行/历史；重建测试运行。
- E2E-05/06/07 Worktree：界面查看合并证据/风险/保护原因；真实移除已合并工作树；`.env`/dirty/untracked/ignored/unmerged/locked/detached/主工作树/计划后状态变化阻止；批量只处理仍安全对象；prune 预览执行；分支保留。
- E2E-08 Node：清理 node_modules/缓存，离线恢复运行。
- E2E-09 Go、E2E-10 Python：隔离环境真实清理与重建/运行。
- E2E-11 全局缓存：正式页面展示只读/可清理、官方清理 Go cache、隔离边界。
- E2E-12 跨语言批量：统一计划/混合结果/失败跳过历史；单测与实测覆盖混合计划禁止 Worktree 与普通清理同一计划。
- E2E-13 中断/取消/重启：取消大批清理显示已取消 0 删除；执行中杀进程后重启显示“上次执行被中断/已中断”，不自动重放，汇总从明细重算。
- E2E-14 真实用户目录只读：Desktop 原生选择器添加真实开发根并扫描，展示真实占用/可清理/保护，无删除/无自动构建/无网络。截图见本机忽略 evidence；不纳入 Git 的私人路径明细。
- E2E-15 原生交互与可访问性：目录选择器添加/确认/移除扫描根；AX 标签/唯一 checkbox label/隐藏已选提示/过滤后全选按可见范围；深浅色、窄窗口、中英文；完整逐键人工走查未全覆盖（PARTIAL）。

## 5. 视觉验收

- 最终候选真实 WKWebView 截图：`docs/dev/cleanup-center-r2/evidence/screenshots/final-01-global-caches.png`、`final-02-projects.png`、`final-03-worktrees.png`（本机忽略，不纳入 Git）；此前还有深色、窄窗口、历史、计划、工作树、全局缓存等截图。
- 已实际查看最终截图：项目页宽表格/长路径截断/底部固定操作栏无遮挡/分区清晰；Worktree 页三操作模式与危险区分、受保护原因显示正常、无横向溢出；全局缓存只读说明与未发现状态清晰。
- 修复过：Worktree 检查器在其他 tab 残留/窄窗口裁剪、隐藏已选误删风险、重复/不明确 checkbox 标签、过时 R1 文案、结果/历史中断展示、英文化 R2 后端原因文本。

## 6. 性能（本轮实测，非 R1 二进制直接对比）

| 场景 | 数据 | 结果 |
|---|---|---:|
| 合成 10,000 文件 node_modules | 1 项目 | 1,368 ms，RSS ~124.8 MB |
| 合成 100,000 文件 node_modules | 1 项目 | 2,262 ms，RSS ~125.1 MB |
| 真实开发目录只读扫描 | 1,182,119 对象/1,548 项目/398 Worktree | 100,062 ms，峰值 RSS 156.6 MB |
| 取消大批清理 | 隔离 lab | 0 删除，界面显示已取消 |
| 100 万文件压力 | — | 未执行（环境安全/时间边界），标记 UNKNOWN |

- 已评估 R1 项目发现两阶段遍历：R2 复用单次扫描结果构建项目/资产/Worktree，避免每文件外部命令/IPC；探针按工具链/全局环境有限次执行并固定 cwd；未发现需要新增第二套缓存基础设施的证据。
- 已知瓶颈：真实目录中 25 处元数据失败、大 target tree_snapshot 的全量复核成本、全局探针（cargo/npm/pnpm/go/python）串行启动开销。
