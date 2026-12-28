# 清理计划与执行机制（Cleanup Execution）

> 依据：`validation/feasibility-results.md` V1/V2/V3、`research/agentdisk.md`（计划再校验过弱、恢复与 journal 教训）、`research/worktrunk.md`（git 原生移除与安全检查）、`security/filesystem-safety.md`。

## 1. 生命周期

```
Scan → Analyze → Classify → Review（用户勾选）→ Plan → Confirm
     → Revalidate（执行前逐项复核）→ Execute（逐项）→ Verify → Report
                                                       ↘ Recover（隔离区恢复，独立流程）
```

- **计划不是权限**：`CleanupPlan` 只是「候选 + 用户选择 + 预期身份」的快照；执行时**每一项**都要重新通过复核（revalidate），任何复核失败 → 该项 `Skipped/Blocked`，继续其余项（不因单项失败回滚已完成项，也不静默吞错）。
- **无法做全局事务**：清理是一组独立的文件系统操作。我们承诺的是「逐项原子性/可判定状态」，不承诺跨项回滚。文案不得出现「全部回滚」。
- 计划只由**用户操作**创建与确认；R1 不提供任何让 AI Agent/模型直接 apply 的接口（MCP 见 `product/agent-artifacts.md`，只读、后续评估）。

## 2. 清理计划数据结构（`CleanupPlan`）

```rust
struct CleanupPlan {
  id: String,                       // uuid v4
  created_at: i64,
  expires_at: i64,                  // created_at + 10min（可配 5–30min）
  scan_generation: u64,             // 生成计划时的扫描代次
  rule_set_version: String,
  app_version: String,
  items: Vec<PlanItem>,
  totals: PlanTotals,               // selected_allocated_unique, reclaimable_est, logical, counts, by_tier
  confirm_token: String,            // 确认时生成的一次性随机 token（防重放/误触）
  state: PlanState,
}

struct PlanItem {
  id: String,
  kind: ItemKind,                   // A: FileTree | B: CargoProfile | Worktree | AppUninstall | Leftover
  action: ItemAction,               // DirectDelete | Quarantine | GitWorktreeRemove | GuideOfficialUninstaller
  rule_id: String, rule_version: u32, tier: Tier, evidence: Evidence,
  roots: Vec<PathBuf>,              // 目标根（顶层，已做父子压缩）
  identity: IdentityProof,          // 见 §3
  estimate: SizeEstimate,           // disk-accounting 口径 4 字段 + files/dirs 计数
  guards: Vec<Guard>,               // 必需复核条件（Lock/Running/Ignored/Dirty/...）
  children_summary: Option<...>,    // 展开时按需查询
  reason_key: String,               // 清理原因 i18n key
}
```

- 计划**过期**（`expires_at`、`scan_generation` 变化、`rule_set_version` 不同、应用重启）→ 执行接口拒绝（`PLAN_EXPIRED`），UI 提示重新扫描；过期计划不可执行，但可用于历史查看。
- 计划只存于内存中的 `PlanStore`（`Mutex<HashMap<PlanId, CleanupPlan>>`，最多保留最近 20 个），不落库；执行结果落库（`cleanup_history`）。
- 计划生成后，**任何**对选中项的勾选变化都要重新生成计划（选择集 = 计划输入）→ 不存在「计划外删除」。

## 3. 执行前二次复核（Revalidate）——逐项检查

| 对象 | 扫描/计划时保存的身份 | 执行前必须复核 | 失败时 |
| --- | --- | --- | --- |
| 文件 / 目录树（规则项） | 根路径、`(st_dev, st_ino)`、类型、`size`、`mtime`（根与子树 newest_mtime）、文件/目录计数、nlink 汇总 | ① 通过受信任根 dirfd 逐段 `openat(O_NOFOLLOW|O_DIRECTORY)` 打开父目录，`fstatat(AT_SYMLINK_NOFOLLOW)` 目标：`(dev,ino)` 一致且类型一致；② 子树 `newest_mtime` 与文件/目录计数未变（任何新增/修改 → `Changed`）；③ 重新跑保护策略（用户保护/排除、MuxLayer 自身、系统关键路径）仍不命中；④ 目标仍在规则允许根内；⑤ 非挂载点（`st_dev` 与父目录一致）；⑥ 若为目录：递归中的任一子目录 `st_dev` 不同 → 视为挂载点，`Blocked(mount_point)` | `Skipped(Changed/Protected/Moved)` 或 `Blocked` 并记录原因；不删除 |
| Cargo 产物（profile/子目录） | 项目根、`target_directory`/`build_directory`、profile 名、目录身份、`.fingerprint` 列表与 mtime | 除通用检查外：① 对 `<dir>/<profile>/.cargo-lock` 做 `flock(LOCK_EX|LOCK_NB)`：**加锁失败 → Blocked（正在构建）**（V2 已验证 Cargo 构建期间持有该锁）；② 复核前重新 `cargo metadata` 确认 `target_directory`/`build_directory` 未变（防止 `CARGO_TARGET_DIR`/配置变化）；③ 只清理白名单子目录/已列出的 `name-16hex` 条目；未知文件保留并报告 | 子项跳过；不影响其他项 |
| Worktree | 仓库路径、worktree 路径、HEAD sha、分支 ref 与 sha、locked 标记、status 摘要（clean/ignored 列表）、base 分支与合并判定 | 重新执行完整 Git 状态检查（见 `security/worktree-safety.md`）：主工作树？locked？dirty/untracked/ignored 非产物文件？detached？未合并/未确认？HEAD/分支已变？构建/Agent 活跃？**任何一项与计划不符 → Skipped**；然后调用 `git worktree remove <path>`（绝不 `--force`）；移除后分支默认保留；若计划包含「删除已合并分支」为**独立 item**，再次验证合并结论 + 分支 tip 未变，用 `git branch -d`（非 `-D`） | 失败保留现场并报告 git stderr（经脱敏，仅路径/错误类型）；重新执行检查 |
| 应用卸载 | Bundle 路径、`(dev,ino)`、bundle id、版本、关联文件列表及每个文件的证据等级/身份 | 应用仍存在且 `(dev,ino)` 相同；应用未重新启动（若运行 → 提示先退出/Blocked）；每个关联文件重新 `lstat` 验证 `(dev,ino,size,mtime)`；共享容器重新检查是否被其他已安装应用引用；保护策略复检；**默认不碰 keychain**；若计划含系统级路径（`/Library/...`）→ `Blocked(admin_required)`（R1 不提供提权） | 应用本体与单文件可分别成功/跳过；共享项跳过并在结果中说明 |
| 隔离区清空 | 隔离 entry id、隔离文件身份、计划 | 隔离文件 `(dev,ino)` 与 journal 一致；状态为 `quarantined`；条目在隔离区内部（containment 校验） | 标 `RecoveryRequired` / 跳过 |
| 任意项（通用） | — | 保护策略（最高优先级）→ 计划过期/代次 → 目标仍在白名单根 → 卷类型为本地内部卷（网络卷/外置卷 R1 不写） | 拒绝 |

> **对比教训**：Agentdisk 的 `recheck` 只比较 `newest_mtime` 是否严格变大（`research/agentdisk.md` 第 6 节），且 Build 项在 recheck 时把 idle 强制为「永远空闲」、reclaim 强制 ≥1；MuxLayer 不采纳这种弱复核。MuxLayer 使用 `(dev,ino,type,size,mtime,count)` 身份 + 专用 guard（flock/git/运行状态）。

## 4. 执行状态模型

**计划级 `PlanState`**：`Pending → Running → (Completed | PartiallyCompleted | Cancelled | Failed)`；另可转 `RecoveryRequired`（journal 不一致）。

**条目级 `ItemOutcome`**（不得只有 Success/Failed）：

| 状态 | 含义 | 计入 freed？ |
| --- | --- | --- |
| `Completed`（成功） | 项内全部目标已按 action 完成（删除/隔离/移除） | 删除：按实际删除文件 blocks 计；隔离：0（计入 quarantined） |
| `PartiallyCompleted`（部分成功） | 项内部分子文件删除/移动成功，部分失败/跳过；逐项明细给出 | 仅成功的那个文件实际 blocks |
| `Skipped`（跳过） | 复核未通过（Changed/Protected/Shared/Locked/NotMerged 等），什么都没动 | 0 |
| `Cancelled`（取消） | 用户在完成前取消；已删的不恢复 | 已删部分计 |
| `Blocked`（阻塞） | 权限不足（EACCES/EPERM）、正在构建、挂载点、需要管理员、应用运行中 | 0 |
| `Failed`（失败） | 执行中出现错误且无任何成功子项（或 git 命令非零退出） | 0 |
| `RecoveryRequired`（需恢复处理） | 隔离移动/journal 写入中断导致状态不确定（如目标消失且隔离目录存在 `*.partial`） | 0（隔离占用单独显示） |

- 执行顺序：先 A 类，再 B/C，最后 D/E/Worktree/应用；同层按大小降序；任一失败继续下一项。
- **取消**：每项开始前、每 256 个删除动作检查 `cancel` 标志；取消后当前项若已删除部分文件 → `PartiallyCompleted` + `cancelled=true`；未开始项 `Cancelled`。取消响应目标：本地 FS 在 1 秒内停止（不保证正在进行的单个不可中断 syscall）。
- **防重复执行**：计划执行前 CAS 状态 `Pending → Running`（`Mutex` 内），重复请求返回 `PLAN_ALREADY_STARTED`；应用崩溃后重启发现 `Running` 的计划 → 标记 `RecoveryRequired`（见 §6）。
- **统计**：每个文件成功删除后累加其实际 `st_blocks*512`（同一 inode 仅在计划内全部链接删完才计，否则 `shared_hardlink` 不计）；`quarantined_bytes` 单独；`volume_delta` 仅作对照展示（`disk-accounting.md`）。

## 5. 文件系统级安全执行（TOCTOU / 符号链接 / 非 UTF-8）

1. **基于目录文件描述符的相对操作**（Unix）：从可信根 fd 开始，逐段 `openat(O_RDONLY|O_DIRECTORY|O_NOFOLLOW)` 打开路径组件（用 `rustix` 安全封装，`unsafe_code = "forbid"` 不破坏；Windows 后续用 `std` + 重新校验）。禁止用扫描得到的完整字符串路径直接 `remove_dir_all`。
2. **复核与删除同 fd 进行**：`fstatat(dirfd, name, AT_SYMLINK_NOFOLLOW)` 得到 `(dev,ino,mode,size,mtime)` 与计划身份比对 → 立即 `unlinkat(dirfd, name, 0)`（文件/符号链接自身）或递归目录（`openat` 子目录 → 递归；最后 `unlinkat(dirfd, name, AT_REMOVEDIR)`）。
3. **不跟随符号链接**：删除递归中 `fstatat` 检测到 symlink → 若计划内该项预期的就是一个 symlink 才 unlink 链接本身（清理项不产生 symlink 目标）；否则跳过并报 `unexpected_symlink`。路径每一段 `O_NOFOLLOW`，杜绝「扫描后被替换为指向他处的 symlink」。
4. **文件被替换**：写操作前 `(dev,ino,size,mtime)` 复核失败 → 跳过该项（不做「尽力删新的那个」）。
5. **挂载点**：递归中发现的子目录 `st_dev` 与父不同 → 跳过该子树并标 `mount_point`；不跨卷删除。
6. **目录被重命名**：父目录组件 `openat` 失败（ENOENT/ESTALE）→ 项 `Skipped(Moved/NotFound)`。
7. **新增文件**：目录计数/mtime 在计划后被修改 → `Skipped(Changed)`；递归删除过程中出现的并发新文件导致 `ENOTEMPTY` → `PartiallyCompleted`（新文件保留）。
8. **硬链接**：`unlinkat` 只删目录项，不跟随到其他链接；释放量按 `disk-accounting.md` 口径 4 判定（`nlink` 在复核时重新读取）。
9. **大小写敏感/不敏感**：APFS 默认大小写不敏感但保留大小写；匹配/排除按实际目录项名称精确比较，不假设大小写敏感；存在同 inode 的大小写变体时由 `(dev,ino)` 身份兜底。
10. **Unicode/非 UTF-8**：内部全程 `OsString`（Unix `OsStrExt::from_bytes`）；比较按字节；展示 `to_string_lossy()` 并标 `lossy`；绝不把 lossy 字符串用于删除。
11. **长路径**：`openat` 逐段打开，不受 `PATH_MAX` 限制（walkdir 扫描阶段的长路径错误会作为扫描 error 报告）。
12. **权限变化**：执行中 `EACCES/EPERM` → 该项 `Blocked(permission_denied)` 并给可读原因；`Execution` **永不提权**（不调用 osascript/sudo/helper），系统级路径在计划阶段已 `Blocked(admin_required)`。
13. 不做 `rm -rf` 等价 shell 调用；不调用 `cargo clean`（会整删 target 含用户文件）；不调用外部第三方清理脚本。

## 6. 中断、崩溃与恢复

- 执行中项目状态先写 `cleanup_history`（`running`）与 `cleanup_plan_items`（`pending`）到 SQLite（WAL，`begin_write` 立即事务，沿用 `storage/db.rs`）。
- 每个文件删除前不做日志（量太大），每个**条目**开始时写 `running`、结束时写终态；崩溃后重启：发现 `running` 的 history 与未完成 items → 该计划标 `RecoveryRequired`，结果页提示「上次清理中断，已完成项见下，未完成项请重新扫描」；不存在自动续跑。
- 隔离移动：两阶段记录：先写 journal `state=moving, quarantine_path, original_path, bytes, dev, ino` → `rename`（同卷原子）→ 更新 `state=quarantined`。启动时扫描 `moving` 项对账：
  - 原件不存在且隔离文件存在 → 置 `quarantined`（完成态，可恢复）；
  - 原件存在 → 置 `failed`（未移动）并清理残留 journal 状态；
  - 两者都存在 → 标 `RecoveryRequired`（不自动删任何一边）。
- 恢复（restore）流程：校验隔离 entry 身份 `(dev,ino)` 与 containment → 检查原路径不存在（冲突则 `RestoreConflict`，不覆盖）→ 父目录存在/可创建 → `rename` 回原路径（同卷）/ 跨卷复制校验 → 更新状态 `restored`。**Git Worktree 的恢复**：若移除时保留了 `.git/worktrees/<name>` 记录（`git worktree remove` 正常会删除该记录）→ `git worktree remove` 成功即无注册记录，恢复只能用 `git worktree add <path> <branch>` 重新注册（需要分支仍在）；若原 Worktree 是 detached HEAD，需 `git worktree add --detach <path> <sha>`。**不承诺恢复后与移除前逐字节一致**：被移除 Worktree 目录若含 ignored 产物不会备份（我们阻止有非产物 ignored 文件时移除；构建产物目录本来就可再生）。
- 隔离条目无法恢复的情况必须明示：源卷已卸载/网络卷不可用、隔离区被手动删除、条目已 purge、「立即彻底删除」的项、`git worktree remove` 后的目录本身（分支保留可重建）。

## 7. 隔离区位置与跨卷

- 位置（macOS）：`~/Library/Application Support/com.mengmian.agentgate/cleanup/quarantine/<plan_id>/<item_id>/...`（复用 Tauri app data dir；权限 0700；不进入 app bundle）。清单 + 历史在 SQLite：`cleanup_quarantine`（`entry_id, plan_id, item_id, original_path, quarantine_path, kind, dev, ino, bytes, state, created_at, expires_at, restored_at`）。
- 同卷：`rename`（原子、不释放空间、`df` 不变——V3 实测）。隔离区页显示「占用中，尚未释放空间」与「清空隔离区（彻底删除）」按钮（二次确认，plan 化；清空才计入 freed）。
- 跨卷（隔离区在启动卷，目标在外置/其他卷）：R1 **不提供**自动隔离移动（避免跨卷复制风险与空间不足/中断）；这类卷在 R1 只读分析；若用户显式选择「移到废纸篓」：macOS 用 `NSFileManager trashItem(at:resultingItemURL:)`（系统负责放入该卷 `.Trashes`，不占隔离区），结果页状态为「已移入废纸篓（未释放）」，不在 MuxLayer 隔离区，不提供程序化恢复（只在 Finder 显示）。`UNKNOWN`：trashItem 在无权限/外置卷的失败模式未实测（V4 未测写操作）。
- 过期策略：默认**不自动清空**；设置里可选「N 天后自动清除隔离区（7/14/30/永不）」，默认「永不」，自动清除前 24h 通知（`tauri-plugin-notification` 已有依赖）。绝不静默清理隔离区。
- 空间不足 / 磁盘满：移动为同卷 rename 不受磁盘满影响；跨卷不提供；清空隔离区无额外空间需求。隔离区与用户数据同卷，提示用户隔离不释放空间。

## 8. Mermaid：计划状态机

```mermaid
stateDiagram-v2
    [*] --> Pending: 生成计划
    Pending --> Running: 用户确认（confirm_token）
    Pending --> Expired: TTL/代次变化/重启
    Running --> Completed: 全部 Completed
    Running --> PartiallyCompleted: 存在 Skipped/Blocked/Partially/Failed
    Running --> Cancelled: 用户取消
    Running --> Failed: 无可执行项或基础设施错误
    Running --> RecoveryRequired: 崩溃/日志不一致
    Expired --> [*]
    Completed --> [*]
    PartiallyCompleted --> [*]
    Cancelled --> [*]
    Failed --> [*]
    RecoveryRequired --> [*]: 用户查看后标记已处理
```

**条目状态机**：

```mermaid
stateDiagram-v2
    [*] --> Pending
    Pending --> Running: 开始执行
    Pending --> Skipped: 预检失败 / 用户取消未开始
    Running --> Completed: 目标完成
    Running --> PartiallyCompleted: 部分子项失败/取消
    Running --> Blocked: 权限/锁/挂载点/运行中
    Running --> Failed: 错误且无成功
    Running --> RecoveryRequired: 隔离移动中断
    Running --> Skipped: 复核身份不符（未动）
```

## R0.1 执行修订（权威）

- **生命周期**：Scan → Analyze → Classify → Review → Plan（不可变快照，默认 10 分钟过期）→ Confirm（显式用户操作）→ Revalidate（只跳过/缩小，绝不新增）→ Execute → Verify → Report → History；不承诺全局事务/回滚（直接删除不可恢复；隔离可恢复仅后续阶段）。
- **状态模型**：Pending / Running / Completed / PartiallyCompleted / Skipped / Blocked / Failed / Cancelled / RecoveryRequired（预留）；结果指标分离：已处理、已删除对象、已隔离对象、预计释放（已删除文件已知占用）、观察到的磁盘可用空间变化、未释放隔离空间、跳过/失败数量与字节；失败/跳过不计释放；取消后已完成直接删除不回滚，未处理项 `Cancelled`。
- **R1 直接删除范围**：仅经结构校验的 Rust incremental 单元；执行期间持锁（`flock(LOCK_EX|LOCK_NB)` 对 `.cargo-lock`，按 profile、固定顺序、持有至删除完成）；锁缺失/被替换/`(dev,ino)` 变化/工具链或子命令未验证/共享 target/构建中 → 阻塞/跳过（`Unknown` 保守）；执行前重跑 `cargo metadata` 与目录身份/计数复核；TOCTOU 通过 fd 相对删除 + 每项 `fstat` 身份核对防护；禁止「先检查锁释放后再删」。
- **Worktree 原则**：R1 仅构建产物清理（复用 Rust 锁协议），不提供移除/prune/删除分支；R2 移除需 `明确已集成（祖先关系）` + 全部阻止条件为空 + 独立复核/确认 + `git worktree remove` 无 `--force` + 保留分支；`.env`/受保护 ignored 阻止移除且无隔离绕过；外部 Agent 未知 → 强提示不冒充空闲。
- **执行所有权**：同一时间全局仅一个计划执行；计划/结果/历史/列表四者一致；执行前复核结果与计划快照差异必须展示；应用重启：进行中标记中断/`RecoveryRequired`（R1 无隔离写入），未完成项保留原样。
