# Stale CGU 与未哈希产物专项

## 1. 旧版 CGU（legacy）
格式 `<crate>-<16hex>.<crate>.<opaque>-cgu.<n>.rcgu.o`（4 段）：R2.1 已支持；R2.2 单元归属要求 16hex 命中 fp 单元 + 目标名匹配 + 内部 crate 名一致 + Mach-O/ELF/COFF 目标文件头。真实 1.90/1.94/1.95/1.98 构建测试通过（`tests/r22_unit_cleanup_test.rs::real_toolchains_unit_cleanup_and_rebuild`）。

## 2. 新格式 dot CGU
`<crate>-<16hex>.<opaque>.<tag>.rcgu.o`（3 段含哈希）：属于该哈希 fp 单元的增量对象；R2.2 规则与 R2.1 相同（哈希+目标名+对象头；或与已验证增量会话同 inode）。MuxLayer `src-tauri` 实测 58,242 个此类对象纳入单元（14.21 GiB 分配，多数与 incremental 会话硬链接 → 共享 16.35 GiB）。

## 3. 无指纹哈希的 active 格式（cdylib/staticlib）
`<crate>.<cgu>.<tag>.rcgu.o`：经隔离实验确认由 `crate-type` 含 cdylib/staticlib 的库单元产生（不是新工具链差异；1.90/1.94/1.95/1.98 均如此）。这类名字没有指纹哈希，**仅凭文件名不能授权**。R2.2 多信号证据：
1. 文件名严格匹配 `<crate>.<cgu 8-64 base36>.<tag 4-16 base36>.rcgu.o`，且 crate 规范化后是同一 profile 中已验证 `.fingerprint` 单元的目标名；
2. 普通文件、非符号链接、读取前后 dev/ino/size/mtime 一致；
3. 文件头为可重定位目标文件（Mach-O `MH_OBJECT`（校验 offset 12 filetype=1）/ ELF `ET_REL` / COFF / wasm）——排除可执行/fat 包；
4. 对象字节内包含 `@/<cgu>` 路径片段（DWARF CGU 路径，与文件名 cgu 完全一致）；
5. 对象字节内包含**当前项目 workspace 根路径**（编译 comp_dir 证据）。

负控（测试 2）：假内容同名文件、真实对象改名 cgu（内部 marker 不匹配）、crate 名无验证目标 → 全部拒绝并保留。

## 4. 其他 checkout 路径的历史 CGU（实测发现）
CodeLeveler 无 active 格式（0 个）；MuxLayer `src-tauri` deps 中 3,072 个 active 对象里：
- 1,536 个含当前 workspace 路径并按上述证据归入 1 个 `OBJECT_CGU_MARKER` 组（alloc 2.30 GiB，reclaim 0.38 GiB，其余与增量共享）；
- 1,536 个（1.98 GiB）编译自另一个工作区路径 `.../MuxLayer-cleanup-center-r1/src-tauri`（R2.1 期间的另一 checkout），对象头与 `@/<cgu>` 标记有效、crate 匹配，但**不含当前工作区路径** → 保守保留为 residual，原因显式列出。它们属于历史遗留构建对象；若未来需要开放，需要更强的跨工作区归属证据，本轮不放开。
