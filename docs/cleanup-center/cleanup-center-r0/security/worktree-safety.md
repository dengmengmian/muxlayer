# Worktree 安全模型（R0.1 修订版）

> 权威版本：替代 R0 原 `security/worktree-safety.md` 中「内容证据同级可移除」「ignored 隔离后移除」的表述。对应决策 D2/D3/D4；产品行为见 `product/git-worktree-cleanup.md`。

## 1. 威胁与失误模型

| 风险 | 触发 | 防护 |
| --- | --- | --- |
| 误删未合并代码/提交 | 仅凭内容相同、branch 名像临时、时间久、创建者 Agent 就移除 | 仅「明确已集成（祖先关系）」可移除；内容证据仅人工审查；未集成/无法确认阻止 |
| 丢失 `.env`/密钥/用户文件 | Git 不保护 ignored（V1 实测 `worktree remove` 成功） | 扫描 ignored；`.env*`/`*.pem`/SSH Key/credentials/用户保护/无法确认 ignored → 永久保护阻止移除；**不移动/复制/删除/隔离**；无绕过入口 |
| 丢失未提交/暂存/未跟踪修改 | dirty/untracked | 阻止移除；仅允许清理构建产物 |
| 丢失活跃任务 | MuxLayer Agent 会话/构建中 | 已确认活跃或正在编译 → 阻止；外部 Agent 状态未知 → 强提示但不冒充已确认空闲 |
| 锁定/外置盘/注册异常/子模块异常 | Git 注册或挂载问题 | 阻止移除；失效注册记录只清理记录（R2），不删现存目录、不 prune 未挂载外置卷 |
| TOCTOU / 计划后状态变化 | 计划生成后用户/AI 继续工作 | 计划快照 + 移除前复核（porcelain/status/合并证据/锁/ignored）；变化 → Skipped，不扩大范围 |
| 执行 hooks / 任意命令 | 项目配置 hooks/wt.toml | 不调用 Worktrunk/项目 hooks；仅 git 只读命令与 `worktree remove`（无 `--force`，不 fallback rm -rf） |
| 恢复缺口 | Agentdisk 恢复不重建 git 注册；Worktree 移除不可恢复目录 | 目录移除不承诺恢复；默认保留分支（提交仍可恢复）；不删除分支 |
| 分支误删 | 把删分支混入清理 | 删除分支是完全独立高级操作，不在默认流程；第一版不提供；仅 `git branch -d` |

## 2. 合并证据分级（必须实现的判定）

- **明确已集成**：确认基准分支（base ref 记入证据）且 `merge-base --is-ancestor <branch_tip> <base_tip>` 退出 0（含 tip 相等/ff/merge commit/rebase 后 ancestry）。才可推荐「移除 Worktree（保留分支）」。
- **疑似已集成**：patch-id 等价、squash 推断、tree 相等、`diff-tree --quiet`、`merge-tree` 结果树 == base 树、rebase 后内容相近、cherry 全部 `-`。仅人工审查线索；默认不选中；不提供移除按钮；不得单一证据自动判断。
- **未集成/无法确认**：ahead>0 无明确证据、detached、无共同祖先、命令失败/超时、base 不确定、子模块/注册异常 → 阻止移除。
- base 候选：本地/upstream 任一 **ancestry** 成立才算明确；不联网 `ls-remote`；不读 Worktrunk 专用配置；`rev-list --all` 禁用（含 worktree detached HEAD，V1 陷阱）。

## 3. 强制保护场景（测试负控，须真实 Git 临时仓库验证）

主工作树；已锁定；未提交修改；暂存区修改；未跟踪文件；`.env`；密钥 `*.pem`/SSH Key/credentials；用户永久保护文件；无法确认的 ignored 文件；未合并提交；Detached HEAD；Git 注册异常；外置盘不可用；子模块异常；正在编译；MuxLayer 管理的活跃 Agent；外部 Agent 状态未知（强提示非阻断，不能标注已确认空闲）；目录已变化；仅内容等价（patch-id/squash/tree/merge-tree）的疑似已集成；失效注册记录（仅清理记录，不删现存目录）；空仓库/无远端/无 base。

**负控门禁**：任何应受保护的 Worktree 被标记可移除、出现移除按钮、进入计划或被实际移除 → 严重失败（FAIL）。

## 4. 操作边界（R1 / R2）

- R1：Worktree 列表/占用/状态只读 + 构建产物清理（复用 Rust 锁协议；不触碰本体/源码/分支/Git 注册/保护文件）；**不提供移除、prune、删除分支**。
- R2：移除 Worktree（保留分支）需独立安全复核与确认（弹窗列出 6+ 复核项）；失效注册记录清理；删除分支另行评估。
- `.env` 保护：默认阻止移除 Worktree；提供查看位置、仅清理构建产物、重新检查；提示用户自行处理；处理后必须重新扫描判断；保护规则优先级高于所有清理规则与勾选，无法通过批量/隔离区绕过。

## 5. 判定伪代码

```
canRecommendRemove = confirmedAncestryEvidence && !main && !locked && !detached && !prunable
  && dirty==0 && staged==0 && untracked==0 && ignoredNeedsProtection.isEmpty()
  && !userProtected && !submoduleIssue && !registrationIssue && !externalUnavailable
  && !dirChanged && !building && activeAgent != "active"
hasUnknownExternal = activeAgent == "unknown"   // 展示「无法确认」，确认弹窗强提示「需注意」
```

疑似/未知/任何字段 Unknown（除外部 Agent 按上）→ 不可推荐移除。