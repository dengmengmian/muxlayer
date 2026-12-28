# R2.1-C Git Worktree 可用性、分类与安全移除

## 1. 统计口径修正（R2 vs R2.1）

- R2 的 398 条“Worktree 记录”实际包含每个仓库的主工作树与额外 Linked Worktree；本轮扫描真实目录结果：Git 仓库 381、主工作树 381、额外 Linked Worktree 19（合计 400 条注册记录，另 4 条 prunable 注册仍包含在 19 中）。
- 主工作树不再参与 status/ignored/merge 探测，`integration=not_applicable`，UI 默认只展示额外工作树（可切换全部）。
- 统计字段：`repositories` / `mainWorktrees` / `linkedWorktrees` / `linkedIntegrated` / `linkedRemovable`；推荐移除率分母只用可判断的额外 Linked Worktree，主工作树不进入分母。
- R2 的 integrated 67 / unknown 323 主要是把 381 个主工作树纳入合并状态计算；修正后（最终扫描数字见 validation.md）：额外 Linked Worktree 19 个中 6 个明确已集成、13 个无法确认（多为外部目录/不可访问/prunable 等），推荐移除 1 个。

## 2. 合并证据三级模型（保持）

- 明确已集成：分支尖端是本地/远程基准分支祖先（fast-forward/merge commit 可达）或已证明被 merge commit 包含；detached/无基准/浅克隆/缺对象/多远程歧义 → unknown，不猜测。
- 疑似已集成：patch-id 等价、内容/树等价等仅内容证据 → 仅人工审查，不自动推荐移除。
- 未集成/无法确认：阻止。
- 基准分支解析每仓库一次复用；只有 Linked Worktree 判断；无上游分支不直接等价为未合并；拒绝没有证据的猜测。

## 3. ignored 文件三分类

| 类别 | 判定 | 移除行为 |
|---|---|---|
| `protected` 永久保护 | 命中保护策略（.env/.env.*、*.pem、SSH key、credentials、本地 DB、用户配置、验收证据等） | 永久阻止移除（`IGNORED_PROTECTED`）；不会自动备份、移动、隔离或删除；独立构建缓存清理若不影响 .env 仍可执行，但移除仍被阻止 |
| `regenerable` 已验证可再生 | 路径等于/位于**严格可复现**产物根：`!requiresReinstall && !requiresNetwork` 的 cleanable project asset（如 `.next/cache` 等已知静态缓存）或 Rust `fullyRegenerableDirs`（profile bundle + 全部 incremental 可清理 + 无未知根文件；或预清理后仅剩已识别 Cargo 根输出/已知 build/examples 输出） | 可被工作树移除，UI 同时建议先走显式预清理；正常项目清理仍按各自规则保护最终二进制 |
| `unknown` 未知 ignored | 其他一切（无锁 node_modules、Electron node_modules、`.venv`、手工放入 target 的文件、用户文件等） | `IGNORED_UNKNOWN` 阻止移除；可检查、先经独立清理计划处理后重新扫描 |

本轮收紧了 R2.1 中间实现：node_modules/venv 等需重装/联网资产**不再**当作可直接随工作树删除的可再生内容；只有严格可复现产物进入可再生类。测试验证：
- 仅含已验证 Rust target：完整预清理（bundle + incremental）→ 重扫（残留最终二进制/根输出仍为可再生）→ 移除成功、分支保留；
- 仅 ignored node_modules（含 lockfile）：初始为 unknown 阻止直接移除 → 通过独立清理计划删除 → 重扫 ignored=0 → 移除成功、分支保留；
- `.env` + 构建产物：可独立清理验证过的构建产物，`.env` 内容与存在保持，移除仍被 `IGNORED_PROTECTED` 阻止；
- target 内手工文件 → 整个 target 归 unknown（不再按名称当可再生）。

## 4. 分步流程与安全移除

1. 选择已集成 Linked Worktree；查看合并证据、阻止条件、ignored 分类；2. 独立确认普通构建清理计划（`rust_profile_artifacts`/增量/资产）；3. 执行后重新读取 Git 状态并重扫；4. 条件满足后单独确认 Worktree 移除计划（不能与文件清理混合：`MIXED_HIGH_RISK_PLAN`）；5. 执行 `git worktree remove`（无 `--force`）保留分支；6. 验证目录消失、注册清除、分支仍指向原 HEAD、主仓库与其他 Worktree 未受影响。

执行前实时复核（`revalidate_removal`）：重新读取 Git 注册与 HEAD/分支、live 状态、构建锁、ignored 实时重新分类并重新计算可再生根；能确认的 `regen` 才放行，读取/分析失败归 unknown/空 → 全部阻止。计划生成后新增文件/修改/未跟踪/ignored 保护文件变化 → 跳过不强行移除（真实测试与 E2E 中的 `DIR_CHANGED` 跳过）。分支或路径变化 → `DIR_CHANGED`。锁文件存在 → `PROTECTED`；detached/无分支 → 阻止；主工作树 `not_applicable` → 阻止。

prune：仅针对缺失目录且父目录位于授权根内的失效注册；必须选择该仓库**全部**失效注册才允许（`PRUNE_REQUIRES_REPO_SELECTION`），范围与用户选择一致，不隐式扩大；拒绝挂载点/外部卷；不删除任何分支。

## 5. 活动状态与并发边界

- MuxLayer 已知管理任务占用 → `active` 阻止；
- MuxLayer 有可靠已知查询且无任务 → `managed_idle`；
- 外部进程不可观察 / 缺少可靠数据 → `unknown`，不展示为“确认空闲”，默认阻止移除（`ACTIVE_UNKNOWN`）；
- 构建锁占用 → `BUILD_IN_PROGRESS` 阻止。
- 本轮未放宽未确认活动状态的默认批量执行约束；只读分析与独立缓存清理仍允许。

## 6. 真实 Worktree 验收（隔离临时 Git 仓库，核心测试 + 正式 Desktop）

核心 `tests/worktree_remove_test.rs` 9 项全绿：merged removal & branch preserved；dirty/staged/untracked/detached/locked/main blocked；prune scope；change after plan skipped；`.env`+unknown block；pre-clean flows；mixed cleanup rejected；protected .env survives cleanup。

正式 Desktop（隔离 lab，最终 build 验证见 validation.md）：
- Worktree 页默认只看额外工作树，指标与筛选（可推荐移除/可先清理/受保护/未知 ignored/需要检查/prune）正确；
- 真实移除 `wt-merged` 与 `wt-regen`（已集成，含可再生/无保护 ignored）：目录移除、Git 注册移除、分支 `feature-merged`/`feature-regen` 保留、主仓库与其他 worktree 完整；
- 含 `.env` 的合并 Worktree 显示 `IGNORED_PROTECTED` 阻止且不可绕过；
- 刷新仓库可发现新建的 merged Worktree（含 `.env` 保护）并重新计算分类。
- 已知边界：Git `worktree remove` 最终检查与 git 执行间仍有极小竞态窗口（上游 Git 行为），无法承诺绝对原子安全；通过计划令牌、实时复核、无 `--force`、执行后校验缓解并文档披露。