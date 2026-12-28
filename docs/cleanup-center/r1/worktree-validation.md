# Git Worktree 只读验证

- 只读 git 调用（`/usr/bin/git`，版本要求 ≥2.43，本机 2.54.0）：`worktree list --porcelain -z`、`status --porcelain=v2 --branch --ignored=matching --untracked-files=all --no-renames -z`、`rev-parse`、`merge-base --is-ancestor`、`rev-list`、`cherry`；净化 env，禁用 fsmonitor/hooks，不 fetch、不写 Git 状态（测试对比清理前后 worktree/branch/status，仓库未变）。
- 展示：所属仓库、主工作树 vs linked、路径、分支、HEAD、locked/prunable/detached、dirty/staged/untracked/conflict、ignored regen / ignored protected、total、build、cleanable、合并证据、保护原因。R1 页面无 remove/prune/branch 删除操作。
- 合并判断：Integrated = ancestry（或当前在 base 分支）；Suspect = tree equal 或 cherry 全 `-`（仅内容证据，提示需人工审查）；Unmerged；Unknown（detached/无 base/git 失败）。
- 保护文件：`.env`、密钥、非可再生 ignored、受保护 untracked 列入 `ignoredProtected`/保护原因；`.git` 不清理；Worktree 本体永不移除；仅其内部通过验证的 Rust incremental 可清理。
- 真实测试：`tests/worktree_test.rs::real_git_worktree_discovery_status_integration_and_read_only` 创建一个真实仓库 + 主工作树 + linked worktree + dirty/staged/untracked/ignored/.env/secret.pem/merged/detached/locked/outside 路径，验证三级合并判定、保护列表、共享同 project id、清理 `wt-feature` build cache 后 git 状态/分支/未提交修改完好。
- Desktop：Worktrees 视图按仓库分组可折叠、搜索、排序（大小/名称）、状态筛选、详情抽屉、Inspector 显示真实 Git 状态；截图 `shots/24-worktrees-grouped.png`、`25-worktree-detail.png`、`38-dark-worktrees.png`、`zh-dev-01.png`。
- 审计修复：ignored 条目的保护规则优先于可再生名称启发式（例如 `target/secret.pem` 或 `build/.env` 即使被 gitignore 也列入保护）。
- 未验证：子模块/嵌套仓库的复杂组合在真实 UI 全流程未逐一构造（核心 worktree 测试覆盖多仓库、outside、locked、detached）；外部卷不可访问时仅显示 Unknown。
