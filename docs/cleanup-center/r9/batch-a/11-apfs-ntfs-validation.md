# 11 APFS / NTFS 计量验证

## APFS（macOS 26，真实 clonefile）

- 属性验证（C 探针 + Rust 单元测试）：`ATTR_CMNEXT_CLONEID`（u64）、`ATTR_CMNEXT_EXT_FLAGS`（EF_MAY_SHARE_BLOCKS=0x1 / EF_IS_SPARSE=0x10 / EF_SHARES_ALL_BLOCKS=0x40）、`ATTR_CMNEXT_CLONE_REFCNT`（u32）可经 `getattrlistbulk` + `FSOPT_ATTR_CMN_EXTENDED` 获取；克隆对共享 clone_id，refcount=2，ext_flags=0x41；普通文件 clone_id=自身 fileid，refcount=1。
- 发现：unlink 其中一个克隆后，幸存者仍报告 `SHARES_ALL_BLOCKS` + `refcnt=2`（系统元数据不衰减）。因此 Batch A 对克隆释放采用保守估算：仍标记共享的对象 `freed_bytes=0`，不计入估计可回收；真实释放通过执行前后 `statvfs` 观测（`observed_volume_delta_bytes`）。
- 测试：
  - `inventory::tests::bulk_detects_apfs_clone_metadata`（真实 clonefile，clone_attrs=true）
  - `accounting::tests::unified_accounting_dedupes_hardlinks_and_clones`（物理字节只计一次）
  - `r9_accounting_test::apfs_clone_purge_reports_zero_freed_until_last_reference`
  - `r9_accounting_test::clone_tree_delete_is_conservative_when_external_reference_remains`
- 审计缺陷复现：审计阶段“APFS Clone 64MiB 报告 freed 64MiB、真实可用空间 0”在当前实现中对单克隆 purge 报告 freed=0 且 shared>0；不再虚报。
- 未完成：部分共享克隆（仅 `EF_MAY_SHARE_BLOCKS`）无法精确计算共享块，计入 `unknown_bytes` 且不计可回收；尚未实现基于 `ATTR_CMNEXT_CLONE_REFCNT` 全卷克隆图或 APFS 快照空间专项统计。

## NTFS / ReFS / 其他 Windows 文件系统

- 分配空间来自 `AllocationSize`；逻辑长度 `EndOfFile`；稀疏/压缩/云占位属性分别映射；FileIdExtd 提供 128-bit 身份（ReFS），FileIdBoth 回退。
- 仅完成 Mac 上交叉编译检查；无 Windows 真机，NTFS/ReFS/exFAT/压缩/稀疏/硬链接/USN 运行验证 **WINDOWS_NATIVE_RUNTIME = BLOCKED**。
