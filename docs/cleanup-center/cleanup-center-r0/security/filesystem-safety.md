# 文件系统安全（Filesystem Safety）

> 依据：`architecture/cleanup-execution.md` §5、`validation/feasibility-results.md` V3、`research/mole.md`（祖先符号链接/校验漏斗）、`research/agentdisk.md`（containment 对抗测试）。

## 1. 核心策略：路径字符串不用于删除，fd 相对操作

- 扫描阶段得到候选路径 `PathBuf`（OS 原始字节）与身份 `(dev, ino, kind, size, mtime, nlink)`。
- **执行阶段**不使用 `fs::remove_dir_all(path)`/`std::fs::remove_file(path)` 递归删除；改为**目录文件描述符相对操作**（macOS/Linux，`rustix`；无 unsafe）：

```
open_root_fd = open("/", O_RDONLY|O_DIRECTORY|O_CLOEXEC)
for component in normalized_absolute_path.components():
    fd = openat(fd, component, O_RDONLY|O_DIRECTORY|O_NOFOLLOW|O_CLOEXEC)   // 每段拒绝 symlink
parent_fd = openat(fd_of_parent, leaf? ...)  // 定位到目标的父目录并保持 fd
st = fstatat(parent_fd, leaf_name, AT_SYMLINK_NOFOLLOW)                     // 复核身份
match expected { (dev,ino,kind,size,mtime) => unlinkat(parent_fd, leaf_name, FILE or REMOVEDIR) }
```

- 递归目录删除：`openat(dir_fd, child, O_RDONLY|O_DIRECTORY|O_NOFOLLOW)` → `fstatat` 检查 `st_dev` 是否等于父目录（跨挂载点 → 跳过并记录 `mount_point`），逐子项 `unlinkat`/递归，最后 `unlinkat(dir_fd, name, AT_REMOVEDIR)`；不跟随任何 symlink；symlink 自身若在计划内（不应出现）只 `unlinkat` 链接；`ENOTEMPTY`（并发新文件）→ 保留并 `PartiallyCompleted`。
- 直接删除只用于白名单规则根（A/B 类）；执行器入口再次验证 items 的路径在允许根 + 非保护 + 规则归属。

## 2. 文件系统对抗情形处理表

| 情形 | 处理 | 依据/状态 |
| --- | --- | --- |
| Symbolic Link | 不跟随；扫描用 `lstat`/walkdir `follow_links(false)`；执行每段 `O_NOFOLLOW`；`lstat` 类型复核；symlink 不计大小、不作为清理目标 | V3 实测 symlink size 小 blocks 0；交叉验证 |
| Hardlink | `unlinkat` 只删目录项；`nlink` 复核；释放量：仅当计划内覆盖该 inode 全部 `nlink` 链接才计，否则计 0 并 `shared_hardlink` | V3 实测：nlink=2，删一不释放 |
| APFS Clone | 删除只影响目录项；`stat` 不可见共享；R1 标 `clone_uncertain`；R2 getattrlist clone-id 去重（仅 sharesAllBlocks）；实际释放以 statfs 对照 | V3；Mole clone_darwin.go 源码 |
| Sparse | 按 `st_blocks*512` 计释放；逻辑大小分行 | V3 |
| 路径规范化 | 内部绝对路径由规范组件拼接（`/` 起，无 `.`/`..`，拒绝含 NUL）；`canonicalize` 仅用于保护匹配（解析 symlink 后再次匹配）与展示，**实际删除不用 canonicalize 结果路径**（会跟随 symlink 改变目标） | 设计 |
| 相对路径 | 拒绝（命令/计划/隔离记录全部要求绝对路径）；`fsutil::home_dir` 失败不会回落相对路径（复用现有约定） | `fsutil.rs` |
| 路径穿越 `..` | 拒绝任何 `ParentDir` 组件（扫描根规范化时解析一次；DB/命令输入校验）；`strip_prefix` containment | — |
| 父/子重叠 | 计划压缩为最顶层；子项归属父项；不重复删/不重复计 | `disk-accounting.md` |
| 挂载点变化 | 递归中 `fstatat` 比对 `st_dev`；发现不同 → 跳过整子树并报 `mount_point`；扫描阶段 `same_file_system` 可选；执行前 `volume_info(path)` 复核卷/local 类型 | V3 机制；未在挂载点实测（UNKNOWN，R2 需测） |
| 文件被替换 | 复核 `(dev,ino,size,mtime,type)` 不符 → `Skipped(Changed)`；不做「删新的那个」 | 设计 |
| 目录被重命名 | 父目录 `openat`/`fstatat` 失败（ENOENT/ESTALE）→ `Skipped(Moved/NotFound)` | 设计 |
| 扫描后文件变化/新增 | 目录 `newest_mtime`/`files`/`dirs` 计数变化 → 计划复核失败 → Skip；执行中出现新文件 → `ENOTEMPTY` 保留 → `PartiallyCompleted` | 设计 |
| 执行前目录身份变化 | inode 比对失败 → Skip | 设计 |
| TOCTOU | 复核与删除在同一个父目录 fd 上进行（`fstatat`→`unlinkat`），窗口最小化；同 uid 恶意进程仍可能在两者之间替换（残余风险，接受并记录）；不提供「按扫描时字符串路径直接删」 | `threat-model.md` T2 |
| 不受信任项目 | 不读/不执行项目脚本、hooks、build.rs；`cargo metadata` 仅解析清单（V2）；`.cargo/config` 在 metadata 下不执行（R2 验证项）；不信任项目提供的「忽略清单」决定删除 | `git-worktree-cleanup.md` |
| 非 UTF-8 文件名 | 内部 `OsString`/`PathBuf` 原始字节；比较按字节；展示 `to_string_lossy` 并标记 `lossy`；删除用原始字节（`unlinkat` 接受 C 字符串：注意 NUL 拒绝；rustix 的 `CString` 转换失败 → 记录错误跳过） | 设计 |
| Unicode 规范化（NFC/NFD） | macOS APFS 名称以原始字节存取；匹配基于实际目录项字节，不依赖 NFC/NFD 规范化字符串；展示可能外观相同但字节不同 | 设计；UNKNOWN 实测 |
| 大小写敏感/不敏感 | APFS 默认大小写不敏感保留大小写：规则匹配按目录项原始名精确 + casefold 比较保护（避免大小写变体绕过保护）；`(dev,ino)` 身份兜底 | 设计 |
| 超长路径 | 执行保持 dirfd 相对（不受 PATH_MAX 限制）；扫描用 walkdir 基于路径字符串 → 超长路径 `ENAMETOOLONG` 记入 `ScanErrors`（不静默） | 设计；未测 |
| 权限变化 | `EACCES/EPERM` → `Blocked(permission_denied)`；不提权；继续其它项 | 设计 |
| 只读文件/不可写目录 | `unlinkat` 受父目录权限约束；失败记 `Failed`（或部分）并说明；不 `chmod` 强制 | 设计 |
| 已删除仍被打开的文件 | 删除后空间可能不释放；结果页提示；计入 `freed_by_items` 与 `volume_delta` 差异说明 | `disk-accounting.md` |
| 被进程锁定的文件（macOS `uchg`/文件锁） | `unlinkat` 可能失败 → 报错；不 chflags | 未测 |

## 3. 非删除操作的安全

- **隔离移动**：`rename(original, quarantine_dest)` 同卷原子；`original` 父目录 fd 校验身份；`quarantine_dest` 必须位于隔离根下（`strip_prefix` + 逐段 openat O_NOFOLLOW 到父目录 + `renameat`）；若隔离根或其父为 symlink → 拒绝。
- **恢复**：目标 `original_path` 重新按 fd 相对定位父目录（必须存在；若不存在：对 Worktree ignored 文件提示先重建 Worktree；不 `create_dir_all` 任意外部路径，除非在安全根内且用户确认）；`lstat` 确认原路径不存在；`renameat(quarantine_parent_fd, qname, dest_parent_fd, aname)`；若冲突 → `RestoreConflict`。
- **清空隔离区（purge）**：只处理 DB `quarantined` 且 containment 校验通过的 entry；fd 相对删除（隔离根 fd 起）；完成后更新状态；不删除隔离区未知文件（孤儿只列出）。
- **查询 git**：`Command` 参数数组、无 shell、固定 PATH、`GIT_OPTIONAL_LOCKS=0`、超时（5s/60s）、环境净化（`GIT_DIR`/`GIT_WORK_TREE`/`GIT_INDEX_FILE`/`GIT_CONFIG_*` 移除，只保留 `GIT_OPTIONAL_LOCKS`/`LC_ALL=C`/`PATH`/`HOME` 等必要项）。

## 4. 必须编写的文件系统集成测试（临时目录，`validation/test-strategy.md` §2）

正常文件/空目录/大文件/大量小文件/符号链接（指向目录外、指向文件、循环）/硬链接（组内与组外）/稀疏文件/文件重命名/文件替换（扫描后换 inode）/文件消失/权限变化（只读父目录）/父子目录重复命中/执行中新增文件（ENOTEMPTY）/不可访问目录/恢复目标冲突/任务取消/隔离移动中断（模拟 journal `moving` 状态）/崩溃恢复/非 UTF-8 文件名（`b"bad\xff\xfe"`）/大小写变体/挂载点（如果能无sudo构造需 skip 标 UNKNOWN）/超长路径（构造深层直到接近限制 → 断言记录 error）。

## R0.1 增补（权威）

- **不依赖字符串路径递归删除**：删除必须由 `openat` 打开的目录 fd 出发，先 `fstat` 核对计划快照中的 `(dev,ino)`/文件身份与最新 mtime/计数，再以 `unlinkat`/逐项操作删除；任何不一致或被替换 → 中止该单元、`Skipped(Changed)`。禁止 `remove_dir_all(path)` 直接作用于计划路径。
- **构建并发与锁**：Rust 清理在删除期间持有经 T1 验证的 `.cargo-lock`（`flock(LOCK_EX|LOCK_NB)`）；锁缺失、被替换、inode 变化、工具链/子命令未验证 → `Unknown` 保守阻止；不允许检查一次后释放再删。
- **符号链接/未知文件**：不跟随；增量单元内出现 symlink 或未知文件 → 整单元保留并展示；候选二进制/共享 target/`.env`/密钥永不进入候选。
- **TOCTOU 负控**：计划生成后目录/文件被替换/重命名、权限变化、新增文件、跨挂载点、大小写不敏感、Unicode/非 UTF-8 名称、超长路径、NUL/相对/`..` → 测试必须覆盖并安全跳过/拒绝，不 panic、不误删。
- **D11**：核心 crate 保持安全 Rust（`unsafe_code = "forbid"`）；如需 `getattrlist` 等系统接口仅限 `src-tauri/src/cleanup/platform.rs` 最小 unsafe，提供安全不变量说明与异常输入/错误路径测试；无法可靠获取的系统信息标记未知；R1 不默认要求 FFI。
