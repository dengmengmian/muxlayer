# 18 资源清理台账

## 隔离与只读边界

- 真实 HOME / 磁盘：仅只读扫描（`bench-muxlayer dev-scan`、`accounting`、`accounting-fast`、`muxlayer-index-real`），未写入、未删除用户文件。
- 所有破坏性实验仅在 `TempDir`（`/private/var/folders/...`）与 `/private/tmp` 隔离目录；测试结束后 TempDir 自动清理。
- 未删除真实 `target`/`node_modules`/Worktree/废纸篓/缓存/隔离区；未安装/切换工具链；未修改系统权限。

## 临时资源（收尾时清理）

- `/private/tmp/muxlayer-r9-index-bench/`（benchmark 数据库/工作目录，benchmark 自行删除各 scale 目录）
- `/private/tmp/muxlayer-r9-batch-a-results/`（本次结果 JSON，仅本地证据）
- `/private/tmp/muxlayer-r9-full-disk.sqlite*`（已由工具删除）
- `/private/tmp/muxlayer-r9-clone-probe/`（clone attr C 探针）
- `/private/tmp/rusqlite-check/`（SQLite 交叉编译可行性探针）
- `/private/tmp/fse-probe/`（FSEvents C 探针）
- `/tmp/inventory_new.rs`、`/tmp/dev-scan*.err`、`/tmp/index-*.err`

清理结果在最终提交后记录于下。

## 收尾清理结果（已执行）

- 已删除：`/private/tmp/muxlayer-r9-index-bench/`、`/private/tmp/muxlayer-r9-batch-a-results/`、`/private/tmp/muxlayer-r9-clone-probe/`、`/private/tmp/rusqlite-check/`、`/private/tmp/fse-probe/`、`/private/tmp/muxlayer-r9-full-disk.sqlite*`、`/tmp/inventory_new.rs`、`/tmp/dev-scan*.err`、`/tmp/index-*.err`、`/tmp/bench_table.md`。
- 进程检查：无残留 `muxlayer-index-bench` / `muxlayer-index-real` / `bench-muxlayer` 进程。
- 测试夹具：`TempDir` 自动回收；隔离 FSEvents watcher 在测试结束时 Drop 停止线程。
- 仓库工作区：仅保留正式代码、测试与 `docs/cleanup-center/r9/batch-a/` 文档，无临时输出文件。
