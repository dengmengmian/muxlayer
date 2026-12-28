# T3/T5 文件系统安全与 TOCTOU 验证

## 实现要点

- `normalize_absolute`：拒绝相对路径、`..`、NUL、非法组件；`open_dir_chain` 从 `/` 开始逐段 `openat(O_NOFOLLOW|O_DIRECTORY)`（macOS `/tmp`、`/var` 为符号链接，因此授权根/配置在录入时 canonicalize，测试基目录也 canonicalize）。
- `unit_snapshot`：通过已打开 leaf fd 读取目录，逐项 `fstatat(SYMLINK_NOFOLLOW)` 记录 `{name,dev,ino,size,mtime_ns,nlink,blocks}`；非 whitelist/非普通文件/异卷/空目录/非 UTF-8 → 拒绝。
- `delete_unit`：重新验证父目录链与 leaf 身份（dev/ino）；在已打开目录 fd 上重新 `unit_snapshot` 并与计划快照**完全相等**比对；随后每个文件删除前再次 `fstatat` 复核（name/dev/ino/size/mtime/nlink/blocks），再用 `unlinkat` 删除；如目录出现新文件、目录被改名/替换、文件变化/消失 → 立即中止并保留剩余内容；最后 `unlinkat(parent_fd, leaf, REMOVEDIR)` 前再次复核 leaf 身份，不跟随 symlink。
- 取消在每个文件前检查；已删文件不回滚；返回 `freed_bytes` 仅计实际 `nlink<=1` 删除的 blocks（硬链接释放 0）。
- **残余竞态边界**：在最后一次文件 `fstatat` 与 `unlinkat` 之间、以及最终 `REMOVEDIR` 前存在极短窗口；若外部进程在同一 fd 上以同名替换文件，fd 相对操作仍限于同一父目录内，最终 leaf 身份复核会阻止目录被错误移除。不声称绝对原子性；无法消除的窗口在此如实说明。

## 测试结果

`tests/fs_safety_test.rs`（11 通过）：
- 路径规范化拒绝相对/`..`/NUL；
- 合法 unit 快照与仅删除该 unit；
- 快照拒绝 unknown 文件、symlink、子目录、非 UTF-8（APFS 创建非法 UTF-8 文件名返回 EILSEQ 的平台事实在测试中处理）；
- 拒绝非 session 名与 unit symlink；
- 快照后被修改/新增/替换/移走 → 跳过且不删；把文件换成 symlink 不跟随外部目标；硬链接释放 0 且外部链接仍可读；
- 取消在开始前停止；合成锁探测与身份；第二把 guard 在释放前互斥；
- 符号链接逃逸测试：父目录 symlink 替换被 `O_NOFOLLOW` 拒绝。

`tests/plan_execute_test.rs` 负控（6 通过）覆盖：计划生成后修改文件内容/重命名/目录替换、锁缺失/被目录替换/被占用、保护规则新增、计划过期、非当前 scan、批量中受保护/构建中跳过、执行中取消。详见 `negative-controls.md`。

## 平台限制

- macOS APFS 实测；Linux/Windows 未验证（代码使用 rustix 跨 Unix 的 fd API，`#![forbid(unsafe_code)]`）。
- 非 UTF-8 文件名：APFS 拒绝创建（测试容忍）；代码仍显式拒绝此类路径，永不清理。
- 不跟随符号链接、不跨卷；挂载点变化/跨卷由 dev 校验与 `open_dir_chain` 防住。
