# T2 Incremental 真实结构与归属

## Cargo 1.95.0 实测结构

真实临时项目（普通 crate + workspace + lib/bin/自定义 profile/自定义 target/build-dir）多次增量构建后的目录：

```
<profile>/incremental/<crate-name>-<hash>/s-<session>/
  *.o                # 编译对象（可能被硬链接到 <profile>/deps/, nlink=2）
  metadata.rmeta     # lib crate 元数据（同样可能硬链接进 deps）
  dep-graph.bin
  query-cache.bin
  work-products.bin
<profile>/incremental/<crate-name>-<hash>/s-<session>.lock   # 0 字节兄弟文件
<profile>/incremental/CACHEDIR.TAG
<profile>/.cargo-lock
```

- 清理单位仅限通过结构白名单的 **session 目录**；crate 目录、`s-*.lock`、`CACHEDIR.TAG`、`.cargo-lock`、`deps`、`fingerprint`、`build`、`doc`、`examples` 与最终二进制一律保留。
- 白名单（`fs_safety::is_whitelisted_incremental_file`）：精确三个 `.bin`（`dep-graph.bin`、`query-cache.bin`、`work-products.bin`）+ stem 仅 ASCII alphanumeric/`-`/`_` 且不以 `.` 开头的 `.o`/`.rmeta`；任何其他文件名（如 `user-notes.txt`、`metadata.txt`、未知 `.bin`）→ 快照失败，session 不入候选并标为 unknown/protected。
- session 名必须 `s-` + ASCII alnum/`-`/`_`；crate 目录名必须包含 `-` 且 ASCII 合法；符号链接/子目录/非 UTF-8/非普通文件/异卷文件均拒绝。
- 归属从官方 `cargo metadata --no-deps --offline` 的 `target_directory`、`build_directory`、`workspace_root` 确认，且 build/target 都必须位于授权扫描根内；否则只读标记 outside，不自动扩权。

## 真实验证（`tests/fs_safety_test.rs` 11 项、`tests/scan_rust_test.rs` 5 项、`tests/cargo_lock_test.rs`）

- 合法 session 快照/删除成功；未知文件、同名非 session 目录、symlink session、子目录、symlink 文件加入后拒绝（RED→GREEN 捕获 `metadata.rmeta` 初期被误判为未知，已加入白名单）。
- 手工放入普通用户文件 → 不进候选；扫描将该目录标为 Protected/Unknown 并保留。
- Workspace 成员合并到 workspace root，成员目录不再重复生成独立 Rust 项目；自定义 target/build 目录与共享 target 见 `project-discovery-validation.md`。
- 多次构建累计会话；清理旧会话后 Cargo 重建会自动生成新会话。

## 未验证范围

- 未验证 Cargo <1.95 或未来版本的文件名/布局变化；代码对非 1.95.x 禁用清理。
- 未逐一覆盖所有 nightly `-Z` 增量实验选项、分布式/远程增量缓存或非 APFS 卷。
