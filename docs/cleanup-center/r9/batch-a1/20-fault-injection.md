# 20 故障注入与安全不变量（Batch A.1）

## 已自动化验证

| 类别 | 场景 | 证据 |
|---|---|---|
| 索引文件不存在 | 首次构建/查询返回 NOT_FOUND，随后可建立 | Tauri `index_sync_queries_and_restart_recovery` |
| 数据库损坏（垃圾文件） | `open_or_recover` 移开并重建，`.corrupt` 留存 | `corrupt_database_is_moved_aside_and_recreated` |
| Schema 版本高于支持 | 打开拒绝 | schema migrate 逻辑（未新增单测） |
| 取消/中断构建 | 回滚当前事务，旧 generation 保持可读 | `cancellation_rolls_back...`、scenario_13、`dropping_writer...` |
| 写入中途崩溃 | 分块 staging 未提交块回滚，旧数据摘要一致；崩溃恢复 0.57 s（5M 合成） | `muxlayer-index-bench --crash-child` |
| generation 发布后回收崩溃 | 旧数据为不可见孤儿，下次 begin 分块清理 | 代码路径 `cleanup_staging_keys`（无故障注入单测） |
| WAL 并发读 | 未提交构建期间 reader 看到旧快照 | `wal_reader_sees_previous_snapshot_while_writer_uncommitted` |
| 排除路径防重入 | 父目录增量刷新不重新引入排除子树 | `excluded_paths_are_not_indexed_or_reintroduced_by_incremental` |
| watcher 不可用 | 强制全量重建，不把“无事件”当“无变化” | Tauri `watcher_unavailable_forces_full_recalibration...` |
| 文件安全回归 | 符号链接/硬链接/克隆/清理计划复核/Git tracked/Cargo 锁等 | `muxlayer-cleanup` 228 passed（本批次未改动该 crate） |

## 未执行 / 缺口

- 磁盘空间不足（受控容量/故障注入）、数据库只读、写入失败错误路径注入。
- 索引清除期间活跃读取、watcher 在重建期间产生事件、旧索引与新排除配置不一致的真实并发注入。
- 真实用户目录上的任何破坏性实验（按边界仅对夹具）。
- 安全不变量清单中的“扫描不删/不卸载/不跑项目代码/不触发下载”由既有 cleanup 测试与代码边界保证，本批次未新增真实运行时审计。

所有真实 HOME/整盘操作均为只读，索引/临时数据库全部位于 `/private/tmp/muxlayer-r9-a1-bench/`（结束后清理）。
