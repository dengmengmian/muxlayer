# R7 已知限制与发布边界（Final）

## 1. 非阻塞 Low 限制（6 项，均有测试/披露，不掩盖正确性/安全/日常可用性问题）

| ID | 限制 | 影响范围 | 保留原因 | 对应测试/证据 |
|---|---|---|---|---|
| L1 | 共享扫描快照仅记录 ≥256 KiB 文件；低于阈值的大文件/重复文件请求返回 `SNAPSHOT_COVERAGE_INSUFFICIENT` 并诚实回退直扫 | 小文件不进入快照复用量化；不影响全盘扫描统计/完整性 | 控制快照体积与内存/DB 膨胀；阈值在覆盖报告 UI 明示“快照记录 256 KB 以上文件” | R7-SCOPE 33/33；R5-LARGE/DUPES；`snapshot.rs` 阈值测试 |
| L2 | “未归属空间”采用卷已用空间减已归属占用，为近似口径（真实全盘 61.7–62.8 GB） | 仅信息展示，不用于清理决策 | APFS 元数据/系统隐藏占用无法精确归属 | R7-REAL 22/22 阶段断言；`disk.rs` 测试 |
| L3 | 增量刷新更新 `recorded_files/version/refreshed_at_ms` 并 bump generation，`files_total/dirs_total/total_*_bytes` 保持基准全量扫描口径直至下一次全量扫描；UI 显示刷新时间/版本并标注聚合口径 | 刷新后列表/派生视图 stale、重扫；聚合总数不是实时增量重算 | 避免硬链接/小文件/包内目录口径漂移造成错误清理决策；执行清理前仍重新校验身份/哈希/最后副本 | R7-REFRESH 16/16（含 refreshed/未更新字段语义 check）；`snapshot.rs`/`diskj.rs` 测试 |
| L4 | 磁盘导航树上限 `tree_node_limit=1,000,000`（目录/包/挂载叶节点）；超过时诚实标记 `tree_truncated`/`tree_nodes_omitted` 并 `partial_reason=node_limit_truncated`，快照拒绝作为完整结果复用；真实全盘 ~807k–818k 目录未触发 | 极大机器可能触发导航树截断（扫描统计不截断，`SnapshotBuilder.record_limit` 4M 记录上限独立诚实报告） | 资源安全上限，避免无限 UI 树内存；不通过无限提高上限掩盖问题 | core `r7_node_limit_refresh_test`（截断/记录上限/拒绝复用/多根取消/权限根变化）；R7-SCOPE 33/33；PERF 30k/150k/500k |
| L5 | 应用元数据（路径大小/签名/probe）按 bundle 目录 mtime+inode 缓存；若应用原地更新不改变 bundle 目录 mtime，可能陈旧直到 TTL/重启（mdls 5s TTL 且不缓存 None） | 应用信息/大小可能短暂陈旧；不影响卸载/保护判断（选择/执行前重新验证） | 避免每次重生 codesign/mdls；提供手动刷新 | `platform.rs`/`apps_api.rs` 测试；R3 87/87；`cleanup_r7_test` |
| L6 | 对已存在路径的排除项 canonicalize 到真实目标（符号链接排除会排除目标真实目录，比词法更严格而不漏排除）；用户 scope 最多 20 根 / 100 排除，policy 排除优先占用 100 配额 | 符号链接别名排除可能影响目标目录；范围/排除数量受限并 UI 明示 | 防止 `/tmp` 别名/大小写绕过；保证至少保护 policy 排除 | `scope.rs`/`scope_api.rs` 测试；R7-SCOPE 33/33；负控 |

操作边界（非缺陷）：
- 隔离区永久清除为分页批量（每页 200、后端每批最多 500），UI 提供全选当前页/加载更多/批次进度；R5/Q 场景已覆盖 >200/500 active entries 的真实分批执行与历史/占用一致性。
- `app` 元数据缓存无全局 TTL（mdls 除外），重启或手动刷新可恢复；已在 L5 披露。

## 2. 用户明确延期
```
LONG_RUNNING_STABILITY = DEFERRED_BY_USER
LONG_RUNNING_STABILITY_BLOCKS_INTEGRATION = NO
LONG_RUNNING_STABILITY_BLOCKS_MODULE_CLOSURE = NO
```
该延期仅适用于原定 30 分钟连续长稳场景；短周期资源回收/取消/重复刷新/性能验收均已 PASS（Memory/REFRESH/STAB/REAL 场景）。

## 3. 范围/资格边界
- `WINDOWS_QUALIFICATION = OUT_OF_SCOPE`、`LINUX_QUALIFICATION = OUT_OF_SCOPE`；仅 macOS 工程实施收口。
- 未请求/授予 Full Disk Access 等额外权限；权限不足目录如实显示 `permission_partial`；真实外接卷未做硬件级扫描验收（仅范围选择 UI/卷发现测试）；单用户单机验证，多用户/多卷环境未测试。
- 正式发布资格：`OVERALL_RELEASE_READINESS = NOT_READY`（未签名 Developer ID、未公证、Updater 私钥未配置、未生成正式发布安装包、未替换 `/Applications/MuxLayer.app`、未 push/tag/release）。此限制不阻塞本地 Cleanup Center 工程模块关闭。

## 4. 历史锁屏阻塞（已解除）
- 上轮记录（2026-12-30 01:05）的 macOS 锁屏阻塞已解除；本文件 §1 以外不再有 BLOCKED 项。历史状态见 `pre-final-summary.json` 与 `21-defect-ledger.md` 保留记录，未删除。
