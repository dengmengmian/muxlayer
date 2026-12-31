# 02 平台原生枚举器（Batch A）

## macOS（`crates/muxlayer-cleanup/src/inventory/macos.rs`）

- `getattrlistbulk(2)` + 固定 256 KiB 8 字节对齐缓冲区，按目录打开 `O_RDONLY|O_DIRECTORY|O_CLOEXEC|O_NOFOLLOW`，不跟随 symlink。
- 请求属性：`NAME/DEVID/OBJTYPE/MODTIME/CHGTIME/FLAGS/FILEID` + `LINKCOUNT/ALLOCSIZE/DATALENGTH` + `FSOPT_ATTR_CMN_EXTENDED` 下的 `ATTR_CMNEXT_CLONEID / EXT_FLAGS / CLONE_REFCNT`。
- 严格按返回位图（`ATTR_CMN_RETURNED_ATTRS`）解析；记录长度/偏移/属性越界校验；缺属性仅对该条目精确 `lstat` 补查并计数（`metadata_backfills`）；属性位图不完整时触发补查，不再无条件逐文件 stat。
- 卷不支持 fork/CMNEXT 属性时，先回退到“基础属性 bulk”，再失败才回退 `read_dir + lstat`（`bulk_fallback_dirs` 计数）；不会捏造元数据。
- 目录身份去重：同一 `(dev, ino_hi, ino)` 只下降一次；firmlink/bind alias 仍记录目录条目但不重复遍历/重复计量文件。
- 云端占位：`setiopolicy_np` 进程级禁止 dataless materialize；`SF_DATALESS` 标记。
- 未做：磁盘扫描 `disk.rs` 本身尚未切换到该枚举器（见 01 文档矩阵）。

真实检测验证（单元测试 `bulk_detects_apfs_clone_metadata`）：在临时目录 `clonefile` 创建 APFS 克隆后，bulk 返回同 `clone_id`、`clone_ref_count=2`、`EF_SHARES_ALL_BLOCKS`，两条记录 `is_full_clone_shared=true`。

## Windows（`crates/muxlayer-cleanup/src/inventory/windows.rs`，`#[cfg(target_os="windows")]`）

- `GetFileInformationByHandleEx(FileIdExtdDirectoryInfo)`（128-bit FileId）优先，`FileIdBothDirectoryInfo` 回退；不使用管理员权限，不安装驱动，不绕 ACL。
- 不跟随/下降 reparse point（symlink/junction/mount point/cloud placeholder）；`FILE_ATTRIBUTE_RECALL_ON_OPEN/ON_DATA_ACCESS`、Offline+reparse、Cloud reparse tag 标记 dataless，禁止触发云下载（枚举本身不打开文件内容）。
- 分配空间取 `AllocationSize`；逻辑长度取 `EndOfFile`；mtime/ctime 取 `LastWriteTime/ChangeTime`（FILETIME → Unix ns）；稀疏标记 `EF_IS_SPARSE`。
- 文件身份：volume serial（`GetVolumeInformationByHandleW`，失败回退卷挂载路径哈希）+ 128-bit FileId；`0` 不视为已知身份。
- 链接数量：bulk 记录不提供 nlink，明确 `nlink_known=false`（不伪造 1）；按需 `FileStandardInfo` 查询 `file_link_count`（用于增量删除后幸存对象刷新与后续执行预检）；`file_identity` 提供跨 API 稳定身份。
- 长路径：需要时自动加 `\\?\` / `\\?\UNC\` 前缀。
- USN Journal：`FSCTL_QUERY_USN_JOURNAL`、`FSCTL_READ_USN_JOURNAL`（Journal ID/最低有效 USN/wrap 检查、USN_RECORD_V2/V3 解析）、可选 `FSCTL_ENUM_USN_DATA`；访问被拒/非 NTFS 返回结构化错误，不要求管理员。
- 标准权限降级：`notify::wait_for_changes` 基于 `ReadDirectoryChangesW`（overlapped + 超时 + 溢出 `ERROR_NOTIFY_ENUM_DIR` → overflowed → 完整校准）；不持久，跨重启必须全量校准。
- 编译验证：`cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc --offline` 通过；**无 Windows 真机/VM，运行时全部未验证**。`muxlayer-index` 因 bundled SQLite 无法在 macOS 交叉编译，Windows 原生索引构建/运行验证属于 Windows CI 待办。
