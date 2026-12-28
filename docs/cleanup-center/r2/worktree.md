# Git Worktree 安全管理

- 发现：复用 R1 发现机制并补齐仓库/工作树身份、主工作树、Bare/嵌套/子模块、移动、失效注册、locked、detached、外部卷/未授权路径、多根目录；只读 Git 官方 porcelain 输出，不 fetch。
- 任务活动：复用 MuxLayer SQLite `agent_sessions`/`agent_tasks` 元数据（不读聊天内容、不新增权限）；区分已知活跃、MuxLayer 管理任务已空闲（`managed_idle`）与无法确认外部活动（`unknown`）。`unknown` 不进入默认批量；无 MuxLayer 任务不等于系统无其他 Agent。
- 集成证据三级：明确已集成 = 目标基准存在且当前 HEAD 是其祖先且无未合并独立提交；疑似 = squash/rebase/cherry-pick 的 tree/patch-id 等价，仅人工审查，不自动移除；未集成/基准不确定/浅克隆/Git 状态不完整 = 阻止。
- 默认分支：解析 origin/HEAD、main/master、上游等；歧义时阻止并允许用户明确选择基准。
- 安全决策：主工作树、locked、detached、未提交/暂存/冲突、未跟踪、`.env`/密钥/受保护本地文件、任何 ignored 内容、构建中、已知活跃任务、外部活动 unknown、Git 状态不完整、外部卷、异常子模块/嵌套仓库、不在授权范围、用户保护/排除规则 → 不可移除。不可用的挂载点不会被当作永久删除。

## Ignored 文件保护

Git 原生 `git worktree remove`（即使无 `--force`）可能带走 ignored 文件，因此默认要求工作树 ignored 总数为 0；不存在“自动备份后强制移除”。仅提供安全的替代操作：仅清理经生态规则确认的构建产物（不删 ignored 用户文件），或保留工作树，并展示保护摘要（不展示文件正文）。

## 实际执行

- 仅用 `git worktree remove <path>`（从不 `--force`/`git clean`/递归删除根目录/手改注册文件）；复核与执行间仍存在并发写入竞态：执行前重新实时检查 status/ignored/HEAD/branch/构建/任务，命令本身若报 modified/untracked 直接跳过，不承诺阻挡极端并发恶意写入。
- 移除永远保留分支；不执行 `git branch -d/-D`。
- 移除后复核：目录不存在、Git 注册移除、其他注册不变、分支存在且指向未变；若官方命令成功但复核异常（如分支被外部改动、其他注册变化），记为部分完成并计入实际释放，不谎报跳过。
- 失效注册：按仓库整体 `git worktree prune --expire now`；仅当该仓库所有失效记录均被明确选中且全部满足条件（目录确实缺失、上级存在且在授权根、非挂载/外部卷、非主/非 locked、通过保护/排除规则、主仓库在授权根）才执行；预览、执行后核实其他注册/分支不变。
- 批量：同仓库串行；状态变化对象跳过且不追加新对象；取消只阻止后续对象，不回滚已删除目录；历史逐项记录。

## 隔离真实验收（摘要）

在临时 Git 仓库/Worktree 中真实执行：已合并工作树移除（目录消失、注册消失、分支存在、HEAD 可解析、其他工作树/主工作树不变）；含可清理构建产物的 worktree 先清理产物再移除；批量中一项在计划后新增未跟踪文件被跳过且晚到文件保留；仓库级 prune 移除失效记录且其他注册/分支不变；`.env`/未提交/未合入/locked/detached/主工作树/未知 ignored/构建中/活跃任务等均被界面与后端阻止。详细用例矩阵与未逐项单独脚本化的组合见 [known-limitations.md](known-limitations.md)。
