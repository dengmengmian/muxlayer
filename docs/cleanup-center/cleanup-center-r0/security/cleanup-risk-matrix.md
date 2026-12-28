# 清理风险矩阵（Cleanup Risk Matrix）

> **R0.1 权威修订**：本表旧版「`~/Library/Logs` 过期日志/`$TMPDIR` 旧文件为 A 类默认勾选」「Cargo 旧 `.fingerprint`/旧 build 默认可清」「Worktree ignored 文件隔离后可移除」均已修改：
> - **A 类（R1）仅经结构校验且满足锁/保护条件的 Rust `incremental` 单元**；`.fingerprint`/`deps`/`build`/`doc` R1 仅统计。日志/临时文件不属于 R1；R4 仅保守识别：未确认归属不默认、不整目录递归；不得仅按时间/路径/文件名判安全；默认勾选必须同时满足归属确认 + 可再生 + 保护未命中 + 无运行冲突 + 无共享误删 + 无未知用户文件（D3）。
> - **`.env`/密钥/用户保护/无法确认 ignored**：永久保护阻止 Worktree 移除；不移动/复制/删除/隔离；无隔离绕过（见 `product/git-worktree-cleanup.md`）。
> - **D12**：大文件/Downloads/重复文件默认不选/不自动；大小/旧/位置/扩展名/同名副本/长期未打开均不能单独成为删除依据。
> - **D4/D9**：Agent 会话/记忆/配置/凭据永久保护；深度卸载个人数据/偏好/容器/Group Containers/账户/凭据/不确定项默认不勾选。
> - 隔离区/废纸篓不计入已释放；未知/无法访问不计为 0；失败/跳过不计释放。


> 对齐 `architecture/rule-engine.md` §5 与 `security/protection-policy.md`。此矩阵是所有规则/检测器实现与评审的验收依据：为每一类内容定义「展示 / 推荐 / 默认勾选 / 批量 / 确认 / 恢复 / 禁止」。

## 1. Tier 定义与行为矩阵

| Tier | 类别 | 示例（macOS） | 可展示 | 可推荐 | 默认勾选 | 允许批量 | 确认级别 | 执行动作 | 恢复能力 | 彻底禁止 |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| **A** 可再生（低成本） | 自动重建、重建成本低、不承载用户数据 | R1：经校验且满足锁/保护条件的 Cargo `incremental` 单元；R4 目标：未运行应用缓存、确认归属且满足保守条件的日志/临时文件（未确认归属不默认、不递归整目录）；R2+：Python `__pycache__`/pytest/mypy/ruff cache、Go build cache、Xcode DerivedData 等需各自验证 | ✅ | ✅ | ✅ 仅当下述条件全满足：`default_selected=true` + `batch_allowed=true` + `confidence=Certain` + 保护未命中 + 守卫满足（应用未运行/构建锁空闲/超过保留期） | ✅（组内） | 计划确认（汇总弹窗） | 直接删除（立即释放） | ❌ 不可恢复（确认弹窗明示）；重建成本文案 | 系统/个人目录；运行中/构建中 |
| **B** 可再生（高成本/需网络） | 可重建但耗时/需网络/影响开发 | Rust `deps`/完整构建产物、Node `node_modules`、`.venv`、Swift `.build`、Python `.venv`、Android/Gradle 项目 `build/`、CMake `build`（有 CMakeCache）、.NET bin/obj、Xcode DerivedData | ✅ | ⚠️ 展示「可重新编译/下载」 | ❌（需用户在开发清理页主动选模式/勾选） | ✅（用户选择后） | 计划确认 + 开发清理模式确认 | 直接删除（Cargo 需锁检查；其他无锁标 Unknown 仅供用户确认） | ❌；重建成本/网络需求明示；pnpm 硬链接/克隆估算说明 | 运行中/构建中 |
| **C** 可重新获取（下载/安装可恢复） | 删了要重新下载或从源恢复，非用户创造 | 旧 `.dmg/.pkg`、pip/uv/cargo registry cache、pnpm/npm store（若清理）、Homebrew 下载缓存、Electron 下载 cache、Gradle/Maven 全局 cache、Xcode iOS DeviceSupport | ✅ | ⚠️（明确提示需重新下载） | ❌ | ❌（建议逐项） | 计划确认（含隔离提示） | 移入隔离区（未释放；清空后释放） | ✅ 隔离区可恢复（原路径空闲） | 用户文档/下载中的私有文件（仅安装包扩展名 + 确认） |
| **D** 应用配置与运行数据 | 用户可重新设置但麻烦；可能含账户/本地项目 | 偏好设置 plist、Application Support、Containers、HTTPStorages/WebKit、Saved Application State、LaunchAgents、应用支持数据库 | ✅（仅应用详情/专项） | ❌ | ❌ | ❌（逐项，不提供全选） | **逐项确认 + 卸载确认弹窗** | 移入隔离区 | ✅ 隔离区可恢复；不承诺应用能正常使用（可能已登录失效） | 钥匙串（永不）；共享容器（禁止）；聊天/密码库/浏览器资料（默认禁选） |
| **E** 用户数据 / 未提交成果 | 不可再生或不可替代 | 个人文档、照片、聊天记录、未提交修改、未跟踪/ignored 工作文件（`.env`、本地数据）、AI 会话/记忆/Checkpoint、数据库文件、VM 磁盘（Docker.raw）、Xcode Archives、模拟器设备数据、大文件（用户选） | 仅专项视图（大文件/重复文件只读列；Worktree 只读状态；Agent 只读汇总） | ❌ | ❌ | ❌ | **单独确认**（大文件/重复/Worktree ignored 隔离）；Worktree 移除按 Git 安全规则 | 隔离区（文件类）/ Git 原生（Worktree 目录） | 隔离可恢复；Worktree 目录不恢复（分支保留）；删除分支不可恢复 | 自动清理/智能清理永不出现 |
| **F** 系统关键 / 无法确认 | 系统或无法证明归属 | `/System`、`/Library` 系统级、系统扩展/驱动/Helper、`~/.ssh`、密钥、MuxLayer 自身、共享容器、Unknown 归属的启发式项 | 只读/不展示 | ❌ | ❌ | ❌ | **禁止删除** | — | — | ✅ 永久禁止 |

## 2. 条件降级规则（必须实现）

| 条件 | 效果 |
| --- | --- |
| 应用正在运行（应用缓存/卸载） | A → 需确认/跳过（不默认；卸载阻止）；注释「运行中的应用无法安全清理」 |
| 构建锁被持有（Cargo `.cargo-lock`） | A/B → `Blocked(build_in_progress)`（整 profile 跳过） |
| 不在保留期内（新于 `keep_recent_days_rust` / 标准阈值） | A/B → 不在候选（不展示为可清理） |
| 证据 `Heuristic` | 任何 Tier → 默认不选、禁止批量、逐项确认；只展示 |
| 证据 `Unknown` | 不进入清理计划（仅提示/隐藏） |
| 应用级共享（Group Container 被其他应用使用） | F：禁止删除，展示原因 |
| 无权限目录（TCC/EPERM） | 扫描 incomplete；项不生成；UI 标注 |
| 外置/网络卷 | 只读分析；不生成可执行计划 |
| 硬链接 `nlink>1` 且无法确认全部链接在选区内 | 可执行仍可（删的是目录项本身），但释放量计 0 并标 `shared_hardlink` |
| APFS clone（未精确识别） | 允许执行但估算标 `clone_uncertain`；结果按 statfs 对照 |
| 计划后变化（身份不符/新增文件/状态变化） | 复核失败 → `Skipped(Changed)` |
| 用户保护命中 | 排除（不展示）/复核 `Skipped(Protected)` |

## 3. 各产品功能的 Tier 映射速查

| 功能 | 主要 Tier | 默认勾选 | 备注 |
| --- | --- | --- | --- |
| 智能清理 | A（推荐组）+ C（需确认组：浏览器缓存/旧安装包/残留）+ 废纸篓（特殊） | 仅 A | `smart-cleanup.md` |
| 开发清理·项目 | A（incremental/缓存目录）+ B（deps/node_modules/.venv/.build/build） | 仅 A（在智能清理/轻量模式） | `developer-cleanup.md` |
| Rust 清理 | 轻量 A；标准 A+B(旧)；完整 A+B；全局缓存 C | 轻量模式全选（A） | `rust-cleanup.md` |
| Worktree | 仅 B（构建产物）；ignored 受保护文件 E（永久阻止移除；不移动/复制/删除/隔离）；Worktree 移除本身 E（Git 语义，仅明确已集成，R2） | 仅 R1 可清理构建产物默认条件满足项；移除无默认（逐项确认） | `git-worktree-cleanup.md` |
| 应用卸载 | 本体（E 特殊：移入隔离区必选）+ 缓存/日志/HTTPStorages（A 深度默认）+ D 类（逐项）+ L3（逐项） | 本体 + A（深度模式） | `application-uninstaller.md` |
| 已卸载残留 | L1 精确 C（默认不选）；启发式 L3（默认不选逐项） | 无 | 同上 |
| 大文件 | E（隔离） | 无 | `large-and-duplicate-files.md` |
| 重复文件 | E（每组保留一份；副本隔离） | 无 | 同上 |
| 隔离区清空 | 已隔离数据（purge 不可恢复） | 用户显式 | `recovery-design.md` |

## 4. 恢复能力矩阵（与 `recovery-design.md` 一致）

| 操作 | 立即释放? | 可恢复? | 恢复方式 | 恢复前提/冲突 |
| --- | --- | --- | --- | --- |
| A/B 直接删除 | ✅ | ❌ | 重建（`cargo build`/重新安装） | — |
| C/D/E 移入隔离区 | ❌（清空前不释放） | ✅ | 隔离区 › 恢复 | 原路径空闲、身份一致、父目录可创建；Worktree 已移除时需先重建 Worktree |
| 清空隔离区 | ✅ | ❌ | — | — |
| Worktree 移除（保留分支） | ✅（目录含构建产物） | ❌ 目录（分支/提交保留） | `git worktree add <path> <branch>`（引导） | 分支仍存在 |
| 删除已合并分支（`git branch -d`） | ❌（忽略不计） | ❌（reflog/远端可能） | 手动 | 需单独确认；不在 R2 默认 |
| 清空废纸篓（R4 可选） | ✅ | ❌ | — | 单独确认 |
| 官方卸载器 | 依应用 | 依应用 | 依应用 | 由用户运行 |

## 5. 金额统计口径约束（防误导）

1. 结果页必须区分：`实际释放（逐项累计）`、`卷可用空间变化`、`隔离区占用（未释放）`、`废纸篓占用（未释放直到清空）`。
2. 估算 `可用释放（估算）` 必须带「估算」字样，且 APFS clone 不确定时提示。
3. 任何 `Unknown`/`Heuristic` 项不能出现在默认勾选集合。
4. 不把「最大可释放」（含需确认/废纸篓）与「已选」混为同一数字（原型 summary strip 两数字分开）。

## 6. 评审检查表（每条新规则提交时必过）

- [ ] 规则有 `id/version/tier/evidence/conditions/default_selected/action` 完整字段。
- [ ] 命中路径在允许根内、有保护排除、不依赖目录名单独判断。
- [ ] A 类才有 `default_selected=true`，且守卫（未运行/未构建/时间）已实现。
- [ ] 有至少 1 个正例 + 2 个负例测试（保护路径、名字相似、边界）。
- [ ] 走隔离区或直接删除在规则中明确；确认文案与恢复能力匹配。
- [ ] 更新 `research/source-evidence-index.md`（若是外部行为借鉴）与 `compliance/reuse-decisions.md`。