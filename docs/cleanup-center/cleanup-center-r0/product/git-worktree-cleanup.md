# Git Worktree 专项（Git Worktree Cleanup）— R0.1 修订版

> 状态：**R0.1 权威**（替代 R0 原 `product/git-worktree-cleanup.md` 的 6 级同权判定、ignored 隔离绕过与阶段划分）。依据：`research/worktrunk.md`、`validation/feasibility-results.md` V1、`docs/dev/cleanup-center-r0-1/decisions.md` D2/D3/D4、`docs/dev/cleanup-center-r0-1/security-corrections.md`、`security/worktree-safety.md`。
> 阶段：**R1** Worktree 列表/占用分析/状态只读 + 符合 Rust 安全条件的构建产物清理；**R2** Worktree 移除（保留分支）、失效注册记录清理、分支删除作为独立高级能力另行评估。

## 1. 原则（硬约束）

1. 三种操作**严格分离**：
   - **操作一：清理构建产物** — 仅处理已确认可再生的构建产物（R1 Rust incremental 等）；保留 Worktree 本体、所有源代码、分支、Git 注册关系、用户文件与受保护内容。
   - **操作二：移除 Worktree** — 独立安全检查与确认；默认保留分支；绝不自动删除分支；不使用 `--force`；不手动 `rm -rf` 后 prune；`git worktree prune` 仅用于**目录已不存在**的注册记录，绝不作为删除现存 Worktree 的方式。
   - **操作三：删除 Git 分支** — 独立高级操作（`git branch -d`，不用 `-D`），不得包含在默认 Worktree 移除流程，不得以清理磁盘为理由默认删除；**第一版（R1）不提供**，R2 是否提供另行评估并强制独立确认。
2. **永久保护优先**：检测到需保护本地文件（`.env*`、`*.pem`、SSH Key、credentials 文件、用户自定义永久保护文件、任何无法确认是否重要的 ignored 文件）→ **阻止移除整个 Worktree**；**不自动移动、不自动复制、不自动删除、不禁用保护**；**不通过隔离区绕过永久保护规则**（R0 原「先把 ignored 文件移入隔离区并移除」流程**已废除**）。提供：查看所在位置、仅清理构建产物、重新检查；提示用户自行处理需要保留的文件。用户自行处理后必须**重新扫描与判断**（不能沿用旧结论）。
3. **禁止安全捷径**（任一单独不得视为可移除依据）：目录久未修改、分支名带 tmp/test/r1/r2/fix、创建者是 AI Agent、用户很久未切换、`git status` 干净、当前分支与主分支文件内容相同、Worktree 不在当前 Desktop 打开、模型判断任务已完成。
4. Git 不保护 ignored 文件（V1 实测 `git worktree remove` 会直接成功）→ 由我们扫描并拦截（见上）。
5. 不执行项目 hooks（`.config/wt.toml`、Git hooks）；不调用 `wt` CLI（Worktrunk 自动执行项目 hooks 有风险）。只调用安全的 git 只读查询与（R2）`git worktree remove`；只读查询设置 `GIT_OPTIONAL_LOCKS=0`；固定 git 路径、参数数组、无 shell、要求 git ≥ 2.43（porcelain 语义，R0 实测 2.54）。
6. Git 不检查合并/未推送 → 我们仍以「未集成」阻止默认移除（指引先合并/推送）。
7. 活动任务三态：**已确认活跃**（MuxLayer 管理的会话正在该目录）→ 阻止；**已确认空闲**（仅表示没有已知/可观察任务，**不得声称所有外部任务均结束**，外部 Agent 状态仍标「无法确认」）；**无法确认**（外部 Agent/Cursor 等不可观察）→ 不自动阻断移除，但确认弹窗必须强提示「无法确认外部 Agent 是否正在此目录工作」，复核项标「需注意」；不得因为未检测到 MuxLayer 自己的 Agent 就展示为外部也已结束。

## 2. 发现与展示（R1）

- 仓库发现：用户配置开发根目录中的 Git 仓库（`.git` 目录或 worktree 的 `.git` 文件）；每个仓库 `git worktree list --porcelain -z`（不支持 `-z` 时按空行解析并记录支持性）。
- 字段（列表 + 详情）：仓库名 | Worktree 名称/路径 | 分支/Detached HEAD/HEAD sha | 是否主工作树 | 是否 locked | 是否 detached | 未提交修改/暂存/未跟踪 | 需保护的 ignored 文件（路径+大小，不读内容）| 未推送/未合并（ahead 数）| 合并状态与证据 | 活动任务（三态）| 构建状态/构建锁 | 构建产物占用 | 总占用 | 最近活动（mtime，仅展示）| 推荐操作 | 风险说明。
- **按所属 Git 仓库分组**（默认）：每组显示仓库名、Worktree 数量、总占用、可清理构建产物、可移除数量、需人工确认数量、受保护/阻止数量；支持展开/折叠/全部展开/全部折叠/搜索/按占用或状态筛选/按仓库组选择。原型准备 3 个仓库 × 27 个不同状态 Worktree（另有 100 个规模测试数据）。
- 基准分支（base）：优先 `refs/remotes/origin/HEAD` → 本地 `main`/`master` → 当前 HEAD；缓存于本次扫描；不联网 `ls-remote`；不读 Worktrunk 专用配置。
- 只读 git 操作：`worktree list --porcelain [-z]`、`status --porcelain=v2 --untracked-files=all --ignored=matching --no-renames`、`merge-base --is-ancestor`、`rev-list --count`（只用 `refs/heads`/`refs/remotes`/`refs/tags`，**不用 `rev-list --all`**——V1 陷阱：含 worktree detached HEAD）、`rev-parse`、`diff-tree --quiet`、`rev-parse ^{tree}`、`merge-tree --write-tree`、`diff` → `patch-id --stable`、`cherry`（仅作疑似线索）。
- **ignored 需保护判定**：`!` 列表中位于已知可再生产物目录（`target/`、`node_modules/`、`.build/`、`.venv/`、`dist/`、`build/` 等开发规则识别）→ 可再生（不阻止移除）；其余一律「需保护」（包括 `.env*`、`*.local`、用户数据、未知路径、无法确认的 ignored）。不读文件内容。

## 3. 合并证据分级（R0.1 修订：3 级，不同级别权限不同）

> 修订说明：R0 的 6 级（SameCommit / Ancestor / NoAddedChanges / TreesMatch / MergeAddsNothing / PatchIdMatch）曾同等视为「已集成」。R0.1 起**只有提交祖先关系证据属于「明确已集成」**；所有内容等价类证据一律降为「疑似已集成」，仅作人工审查线索，不默认选中、不自动移除。

| 级别 | 证据 | 判定 | 可执行操作 |
| --- | --- | --- | --- |
| **明确已集成**（confirmed） | 确认目标基准分支（base ref 记录在证据中）；`merge-base --is-ancestor <branch_tip> <base_tip>` 退出 0（含 branch tip == base tip / fast-forward / merge commit / rebase 后 ancestry 成立）；分支无本地待保留内容且无其他保护条件 | 唯一允许推荐移除的证据等级 | 可推荐「移除 Worktree（保留分支）」并默认选中（仍须独立确认 + 移除前复核） |
| **疑似已集成**（suspect） | 内容等价线索：整段 diff 的 `patch-id` 与 base 上某提交相等；squash merge 推断；`tree(branch) == tree(base)`；`git diff-tree --quiet <merge-base> <branch>` 无新增变更；`git merge-tree --write-tree <base> <branch>` 结果树 == base 树（未产生明显新增内容）；rebase/cherry-pick 后内容相近；`cherry` 全部 `-` | **仅人工审查线索**；默认不选中；**不得**仅凭任一单一内容证据自动判断可删除 | 展示证据与「需人工审查 · 不自动移除」；不提供移除按钮（R2 亦如此）；引导用户自行核对后处理 |
| **未集成 / 无法确认**（unmerged/unknown） | ahead > 0 且无明确已集成证据；detached HEAD；无共同祖先；git 命令失败/超时；base 无法确定；注册/子模块/目录状态异常；合并文件冲突或无从判断 | 默认阻止移除 | 仅查看提交/证据/清理构建产物（若安全） |

- 多个 base 候选（本地/upstream）：仅当**祖先关系**在确认的 base 上成立才可标「明确已集成」；基准变化需重新评估。
- 仅内容证据永远不升级为「明确已集成」；不得把「文件相同/内容相似/时间早」直接视为安全删除证据。
- 分支保留是默认语义；即使未集成，移除 Worktree 保留分支不会丢提交，但我们仍阻止「未集成」的默认移除以避免用户误判。

## 4. 决策表（10+ 类状态，fail-closed）

| 状态 | 判定 | 可移除？ | 可用操作 |
| --- | --- | --- | --- |
| 主工作树 | porcelain 第一条/主目录 | 否 | 仅清理构建产物、查看 |
| 已锁定（locked） | porcelain locked | 否（不提供 unlock） | 查看；可清理构建产物（若未编译） |
| Detached HEAD | porcelain detached | 否（先建分支/导出） | 查看 HEAD；构建产物清理 |
| 未提交修改 / 暂存区修改 / 未跟踪文件 | status v2 `1/2/u/?` | 否 | 查看修改；仅清理构建产物 |
| **受保护本地文件（.env / 密钥 / 用户保护 / 无法确认 ignored）** | ignored 需保护列表非空 或 用户永久保护 | **否（永久保护；无隔离绕过）** | 查看位置、仅清理构建产物、重新检查；提示用户自行处理文件后**重新扫描** |
| 未合并提交 | ahead > 0 且非明确已集成 | 否 | 查看未合并提交；仅清理构建产物 |
| **疑似已集成** | 仅内容证据（§3） | **否**（不默认移除；不自动） | 查看证据（人工审查）；仅清理构建产物 |
| 无法确认 | base/集成未知、git 失败、子模块异常、注册异常、外置卷不可用、目录已变化 | 否 | 查看；清理构建产物（仅在可确认时） |
| 已确认活跃任务（MuxLayer 会话） | 会话 cwd 命中且 active/waiting | 否 | 查看；不可清理构建产物 |
| 外部 Agent 无法确认 | 外部 Agent 不可观察 | 仅当其他全部条件满足且「明确已集成」时**可移除但强提示**（确认弹窗 + 复核项「需注意」）；不作为「空闲」展示；若用户要求保守可在设置禁止 | 移除（保留分支）需额外确认 |
| 正在编译 | 构建锁持有 | 否 | 等待结束；清理构建产物被阻止 |
| 目录已变化 | 扫描后目录/Git 状态发生变化 | 否（重新检查） | 重新检查、重新扫描 |
| 失效注册记录（prunable） | porcelain prunable 且路径确实不存在且非未挂载卷 | 仅 `git worktree prune` 语义清理记录（不删现存目录）；R2 提供，R1 只读 | 查看；清理记录（R2） |
| 目录不存在的注册记录 / 外置盘未挂载 | 路径不可访问 | 否（不 prune 未挂载外置卷） | 查看 |
| 正常使用中的其他 Worktree（明确已集成但构建中/锁定等） | 由上述条件组合 | 否 | 查看、仅清理构建产物 |

**决策函数（R2 移除流程；fail-closed）**：

```
removable = integration == Confirmed(ancestry, base)
            && !main && !locked && !detached && !prunable
            && dirty == 0 && staged == 0 && untracked == 0
            && ignored_needs_protection.is_empty()
            && !userProtected && !submoduleIssue && !registrationIssue && !externalUnavailable
            && !dirChanged && !building
            && !(activeAgent == MuxLayerActive)   // 外部 Agent unknown → needsExternalWarning（不阻断但强提示）
            && !planExpired && revalidate_ok
```

- 任一字段 `Unknown` → 视为不可移除（除外部 Agent 的不可观察状态按上表「可移除但强提示」处理）；R1 不执行任何移除。

## 5. 三种操作执行边界

| 操作 | 阶段 | 前置 | 执行 | 结果 |
| --- | --- | --- | --- | --- |
| 清理构建产物 | R1 | Worktree 可读；内含可识别构建产物；未编译/未活跃/未受保护等（复用 Rust 锁协议） | 统一清理计划（直接删除 incremental；R2 扩展） | 结果/历史；**不触碰** Worktree 本体/源代码/分支/Git 注册/受保护文件 |
| 移除 Worktree（保留分支） | **R2** | 明确已集成 + 干净 + 无保护文件 + 无活跃任务 + 未构建 + 复核通过；R1 不提供 | 复核全部状态 → `git -c core.hooksPath=/dev/null worktree remove <path>`（无 `--force`）→ 成功记录分支仍存在（`rev-parse`）；失败展示 stderr 摘要，**不 fallback 到 rm -rf/--force** | 历史（保留分支）；不提供恢复目录；分支约定保留 |
| 清理失效注册记录 | R2 | prunable 且路径不存在且非未挂载卷 | `git worktree prune` 仅影响目录不存在的记录；先列出确认；不手写 `.git/worktrees` | 历史 |
| 删除分支（单独） | 延后评估 | 独立高级确认；非 base/默认分支；`git branch -d` 自带合并检查 | 不在默认流程；第一版不提供 | 不可恢复（除非远端/reflog） |

- 移除确认弹窗必须：明确目标、展示 6+ 安全复核项（可含「需注意」状态）、说明保留分支、不使用 `--force`、目录不可恢复、清理计划快照只含当前对象、执行前复核只跳过/缩小。
- **移除前二次复核**：重跑 porcelain + status + 合并证据 + 锁 + ignored 扫描；任一变化 → `Skipped` 并展示差异；确认「已移除」后验证分支 ref 仍存在并记入历史。
- R1 详细状态：R1 完整模式之外的原型仅只读 + 构建产物清理；inspector 不显示移除/prune 按钮；R1 页面文案明确「移除 Worktree 将在后续阶段提供」。

## 6. 不做/缓做

- 不提供强制移除、解锁、`--force`；不自动修复 Git 注册；不支持子模块异常自动处理。
- 构建缓存复用（Worktrunk copy-ignored/APFS reflink）仅 R0 研究，不开发；未来需独立验证共享依赖与并发构建隔离。
- 不删除分支；不自动合并；不执行项目脚本/hooks。

## 7. Mermaid：R0.1 安全判断流程

```mermaid
flowchart TB
  S["porcelain 发现 Worktree（按仓库分组）"] --> M{"主工作树?"}
  M -- 是 --> X1["仅清构建产物"]
  M -- 否 --> L{"locked / detached / 未提交 / 暂存 / 未跟踪 / 子模块异常 / 注册异常 / 外置盘 / 目录变化?"}
  L -- 是 --> X2["阻止移除"]
  L -- 否 --> P{"受保护本地文件 (.env / 密钥 / 用户保护 / 无法确认 ignored)?"}
  P -- 是 --> X3["永久保护：阻止移除；不移动/复制/删除/隔离；可查看位置 + 仅清构建产物 + 重新检查"]
  P -- 否 --> G{"合并证据"}
  G -- "明确已集成（祖先关系）" --> A{"MuxLayer 活跃任务 / 正在编译?"}
  G -- "疑似已集成（仅内容证据）" --> X4["仅人工审查；不默认移除；不提供移除按钮"]
  G -- "未集成 / 无法确认" --> X5["阻止移除；展示原因与证据"]
  A -- 是 --> X6["阻止"]
  A -- 否 --> W{"外部 Agent 状态未知?"}
  W -- "是" --> WN["可移除（R2）但强提示 + 需注意复核项"]
  W -- "否（已确认空闲/无）" --> OK["R2：计划快照 → 复核 → git worktree remove（无 --force）→ 保留分支"]
  WN --> OK
```