# 隔离区、废纸篓与恢复（Recovery Design）

> 依据：`validation/feasibility-results.md` V3（同卷移动不释放空间、删除才释放）、`research/agentdisk.md`（隔离 rename + journal + 恢复缺口）、`architecture/cleanup-execution.md`（状态机/中止/崩溃）、`security/protection-policy.md`。

## 1. 核心矛盾与裁决

用户清理磁盘是为了**立即释放空间**；但隔离区/废纸篓同卷移动只是 rename，**空间并未释放**（V3 实测：`mv` 后 `df` 不变，删除隔离内容后 +64 MiB）。

裁决（写入规则与 UI 硬约束）：
- **A 类可再生缓存/构建产物** → **直接删除**（默认），立即释放；不可恢复；确认弹窗明示。
- **C/D/E 类（安装包、应用数据、用户文件、Worktree ignored 文件）** → **移入 MuxLayer 隔离区**（同卷 rename），可恢复；**不计入已释放**；结果页分开显示「已释放」与「隔离区占用」；清空隔离区（显式二次确认）后才计入释放。
- **不允许自动处理** → 系统级/管理员项/未知归属 → 不进入计划或 `Blocked(admin_required)`。
- 绝不把「移入隔离区」的字节加进「实际释放」。

## 2. 方式对比与按对象选择

| 方式 | 原理 | 释放空间时机 | 可恢复 | 权限 | 适用对象 | 采用 |
| --- | --- | --- | --- | --- | --- | --- |
| 直接删除（fd 相对 `unlinkat`/递归目录） | 解除目录项 | 立即（硬链接/克隆/快照例外） | 否 | 用户 | **R1：仅经校验的 Rust incremental 单元**（确认归属/可再生/全安全检查/显式确认，D3）；R4 目标：未运行应用缓存、确认归属的保守日志/临时文件；R2 精细清理须经验证 | ✅ 仅 A 类确认后直接删除；B 类不由本方式默认处理 |
| 系统废纸篓（`NSFileManager trashItem`） | 系统移动到该卷 `.Trashes` | 清空废纸篓后 | 用户可在 Finder 恢复 | 用户 | 可选：外置卷/跨卷的 C 类；R1 默认不自动用（外置卷只读分析）；不纳入 MuxLayer 隔离记录 | ⚠️ 仅明确用户选择时（R2+ 可评估） |
| **MuxLayer 隔离区** | 同卷 `rename` 到 app data 下隔离根 + SQLite journal | 清空隔离区后 | 是（校验身份 + 原路径空闲） | 用户 | 应用卸载（本体 + 所有关联项）、旧安装包、大文件、重复文件副本、启发式残留、Worktree ignored 文件 | ✅ 默认用于 C/D/E 可恢复项 |
| 应用官方卸载程序 | 应用自带逻辑 | 由应用决定 | 由应用决定 | 可能请求 admin | 带官方卸载器/系统扩展/驱动的应用（Docker、VPN、安全软件等） | ✅ 优先**引导**用户运行，不自动执行 |
| 工具链官方清理命令 | 如 `cargo clean`、`brew cleanup` | 立即 | 否 | 用户 | 开发清理 | ❌ 不自动调用（`cargo clean` 整删含用户文件；`brew` 涉及第三方）；仅展示说明与文档 |
| Git 原生 `git worktree remove`（无 `--force`） | 删除工作目录 + 移除注册 | 立即（目录内构建产物亦释放） | 目录不可恢复（分支保留可重建） | 用户 | 已合并/干净/无 ignored 需保护的 Worktree | ✅ Worktree 移除唯一方式；ignored 文件先隔离 |
| 组合（应用 = 可选官方卸载流程引导 + 自研卸载；Worktree 不使用隔离绕过） | — | — | 部分 | 用户 | 见 §4；R0.1：`.env`/受保护 ignored 禁止移除且不移动/复制/删除/隔离 | —（Worktree 移除不承诺恢复；分支保留） |

## 3. MuxLayer 隔离区

- **位置**：`<app_data_dir>/cleanup/quarantine/<plan_id>/<entry_id>/<原名>`（macOS 默认 `~/Library/Application Support/com.mengmian.agentgate/cleanup/quarantine/`，复用 Tauri `app_data_dir`，目录 0700、文件 0600 沿用/收权限；与 MuxLayer 其他数据同卷）。
- **仅同卷**：只对与隔离根同一 `st_dev` 的目标执行隔离（R1 约束）；跨卷目标 R1 不提供自动移入隔离区（`CLEANUP_VOLUME_UNSUPPORTED`/只读分析）；可选「移到废纸篓」由系统处理（R2+，见 §2）。
- **移到隔离区的单条目原子性**：数据库两阶段 journal（`cleanup_quarantine.state`）：
  1. `INSERT state='moving'`（保存 original_path、quarantine_path、dev/ino/bytes、plan/item、rule）。
  2. `rename(original, quarantine_path)`（同卷原子；目标父目录先创建）。
  3. `UPDATE state='quarantined'`；若 rename 失败 → `state='failed'` 并记录失败原因，原文件未动。
  4. 启动对账（见 §5）。
- **恢复（restore）**：
  1. `dryRun` 预检：entry 存在且 `state='quarantined'`；`quarantine_path` 在隔离根之内（`strip_prefix` 且逐段 `openat(O_NOFOLLOW)`，防 symlink 逃逸）；`lstat(quarantine_path) == (dev,ino)`（与 journal 一致）；`original_path` 当前不存在（`lstat` 不存在；若存在 → `RestoreConflict`，**不覆盖**）；父目录存在或可创建（`create_dir_all` 校验父级不在 system 路径、不是 symlink）。
  2. 执行 `rename(quarantine_path, original_path)`（同卷原子）；更新 `state='restored'`，`restored_at`。
  3. 冲突/权限/原路径被占用 → 保持 `quarantined`，返回 `RestoreConflict`/原因；不删除隔离副本。
  4. 若原卷不可用/外置卷 → 拒绝并说明（`CLEANUP_QUARANTINE_UNAVAILABLE`）。
- **清空（purge）**：显式选择条目或全部 → 生成 `CleanupPlan`（`action=DirectDelete`，kind=quarantine_purge）→ 二次确认（不可恢复）→ 执行器按隔离区路径 fd 安全删除 → 更新 `state='purged'`，`freed_bytes` 用删除前实测（硬链接口径；隔离区内通常 nlink=1；若隔离期间文件被其他链接引用则少计）→ 计入实际释放（同时用 `statfs` 前后差对照）。
- **过期策略**：默认**永不自动清除**（`quarantine_auto_purge_days=0`）；用户可设 7/14/30 天，到期前 24 小时系统通知（`tauri-plugin-notification` 已有依赖，R3 接入），到期仅生成待确认的 purge 提示，不静默删除（除非设置明确开启）；`expires_at` 落库。
- **占用展示**：隔离区页面显示「占用中 · 尚未释放」；结果页 `quarantined_bytes` 单列；磁盘分析不计隔离区为已释放。
- **隔离期间文件变化**：隔离条目在隔离区中保持原样；恢复前 `lstat` 校验 dev/ino；若用户在 Finder 手动修改隔离区内容导致 inode 变化 → 恢复前检测失败（`CLEANUP_HISTORY_CORRUPT`/拒绝），不猜测。
- **journal 丢失/数据库损坏**：启动对账扫描隔离根下的孤立目录（无 DB 记录）→ 只读列出「孤儿隔离内容」并提示，不自动删除；DB 记录指向不存在文件 → 标 `recovery_required`。

## 4. Git Worktree 的恢复语义（特殊处理）

1. Worktree 移除使用 `git worktree remove <path>`（无 `--force`）——Git 会删除工作目录、清理 `.git/worktrees/<name>` 注册；**分支保留**（`git worktree remove` 不删分支）。
2. 因此 Worktree 目录本身**不可从隔离区恢复**（R1 不移动整个工作目录进隔离区——工作量目录极大且会破坏 Git 注册引用）。可恢复的只有「先移入隔离区的 ignored 文件」（如 `.env`），恢复路径即原 Worktree 内路径——若 Worktree 已被移除，该父目录已不存在 → 恢复需先重新创建 Worktree（`git worktree add <path> <branch>`，或用户手动指定位置）。
3. 恢复指引（UI 文案）：`隔离区 › .env → 恢复` 时若原路径父目录不存在，提示「该 Worktree 已移除；请先重新创建 Worktree 到原路径，再恢复此文件」。提供「重新创建 Worktree 并恢复」的引导（R2：调用 `git worktree add <原路径> <branch>`，不自动执行，需用户确认；若分支已删除 → 提示无法重建）。
4. 若移除时是 detached HEAD（R1 阻止自动移除；如用户显式确认后移除），原 HEAD sha 存在历史记录中，恢复可用 `git worktree add --detach <path> <sha>`（R2 引导，不自动）。
5. 失败恢复：`git worktree remove` 失败（非零退出/目录被占用/状态变化）→ `git` 不做部分删除（或按 git 自身行为），我们报告原始 stderr 的用户可读摘要，不改用 `rm -rf` 兜底。
6. 失效注册记录（目录已缺失，prunable）：`git worktree prune`（单条或 `--expire now` 语义）只清理注册，不删任何现存目录；需先确认路径不是「外置卷未挂载」（检查父卷/挂载表，若无法确认则标记 `Unknown` 不自动清理）。

## 5. 应用卸载的恢复语义

- 应用本体、缓存、日志、偏好、容器等均移入隔离区（同卷）；恢复 = rename 回原路径（校验原路径空闲；`/Applications/X.app` 恢复后 LaunchServices 会重新识别，无需额外注册；容器/偏好恢复后应用重新读取）。
- 不恢复：已「立即彻底删除」的项；用户手动从隔离区删除的项；清空后的项。
- 官方卸载器执行的清理不走我们的隔离区（不可恢复，由对方决定）。

## 6. 异常与崩溃对账（启动时）

| 场景 | 处理 |
| --- | --- |
| `moving` 状态条目：原路径不存在且隔离文件存在且 inode 同 | 置 `quarantined`（移动实际完成） |
| `moving`：原路径存在 | 置 `failed`（未移动；隔离路径若有残留不删，标 `recovery_required` 供检查） |
| `moving`：原路径与隔离文件都不存在 | 置 `recovery_required`，提示人工检查 |
| 历史 `status=running` 且无 `finished_at` | 标 `RecoveryRequired`；展示已完成项；不自动续跑 |
| 隔离路径 inode 与 journal 不一致 | 标 `recovery_required`；禁止 restore/purge 自动操作，只读显示 |
| 孤儿隔离目录（无 DB 记录） | 列出、不自动删；提示用户手动处理或联系支持 |

## 7. 不可恢复操作清单（UI 必须明确）

1. A 类直接删除的缓存/构建产物/日志/临时文件。
2. Worktree 移除后的工作目录（分支、提交仍保留）。
3. `git branch -d` 删除的已合并分支（需单独确认；`-D` 在 R1 不提供）。
4. 清空隔离区后的条目。
5. 官方卸载器/第三方工具执行的结果。
6. 已删除仍被进程打开、被 APFS 快照/克隆引用导致空间延后释放的文件（恢复不可行，空间释放时间不可控）。

## R0.1 隔离与恢复修订（权威）

- **D3**：确认归属、确认可再生、满足全部安全条件的 A 类（R1 仅 Rust incremental）在用户明确确认后**直接删除**并立即释放空间，不要求先移入隔离区；A 类只是推荐资格，不是跳过其他检查的理由；未知/个人/共享/配置/无法确认内容不得因时间早而成为 A 类。
- **R1 无隔离区流程**：R1 不提供隔离区 UI/恢复/清空；不创建空占位入口（D10）。需要恢复能力的对象（C/D 类等）在 R3/R4 才进入隔离区；隔离区字节不计已释放。
- **Worktree `.env` 等永久保护**：禁止移除 Worktree；**不移动/复制/删除/隔离**；不提供隔离绕过入口；仅查看位置/仅清理构建产物/重新检查；用户自行处理后必须重新扫描判断。
- **应用卸载**：移入隔离区（未释放，可恢复）；恢复不覆盖冲突文件；结果/历史区分本体移除/关联清理/隔离/后台组件/官方流程未完成/个人数据保留。
- **恢复冲突/失败**：原路径被占用不覆盖，条目保留并显示错误；恢复后更新列表/历史；恢复不产生释放。
- **禁止**：将废纸篓/隔离区占用统计为已释放；对不可靠恢复的对象展示恢复承诺；部分失败/取消回滚已直接删除项。
