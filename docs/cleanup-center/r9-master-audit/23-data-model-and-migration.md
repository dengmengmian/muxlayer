# 23 数据模型与迁移

## 1. 目标核心数据模型（摘要）

- **Volume**：volume_id(UUID/guid), mount_point, fs_type, cluster_size, capabilities, generation。
- **FileEntry**：id, volume_id, dir_id, name, kind, size_logical, allocated_bytes, file_identity(volume_guid+file_id 或 dev+ino), nlink, flags(dataless/sparse/compressed/reparse), mtime_ns, ctime_ns, btime_ns, clone_group, scan_generation, deleted。
- **DirectoryEntry**：id, parent_id, volume_id, name, mtime_ns/ctime_ns, file_id/ino, flags, generation, deleted；另存全路径或物化 path 缓存。
- **DirectoryAggregate**：dir_id, allocated/logical, direct_bytes, file/dir counts, category bytes, newest_mtime, computed_generation（避免每次递归求和）。
- **ScanGeneration**：id, scope_fingerprint, scanner_version, rule_set_version, protection_version, time, status(complete/partial/cancelled/failed)。
- **ChangeCursor**：volume_id, journal_kind, journal_id, cursor(event_id/next_usn), valid_range, updated_at。
- **DirtyDirectory / ChangeQueue**：dir_id, reason, generation。
- **FileContentCache**：key(dev/file_id, path?), size, mtime_ns, ctime_ns, hash_algo, hash, verified_generation。
- **RuleMatch**：rule_id/version, target_ref, level, reasons_json, generation。
- **ProtectionDecision**：path/component key, rule_id, reason, source(builtin/user), policy_version。
- **Candidate / Plan / ExecItem / QuarantineEntry / History**：保留现有语义并加 `index_generation`, `accounting_confidence`, `shared_bytes`, `released_observed` 字段。
- **ApplicationIdentity/Association**：app identity 来源（bundle/registry/msi/appx…）、安装位置、状态、证据、owner 引用。
- **ScanScope / Exclusion**：保留现有 scope 解析；增加 system/external/network 分层与只读参考区。

## 2. 权威来源与不变量

- 文件存在/大小/身份的权威来源是**文件系统实时状态**；索引只是加速缓存，执行前必须实时校验。
- 每个数字必须关联 `scan_generation` 与 `scope`；不同代际不可混合显示为同一快照（现有 `generation` 机制保留扩展）。
- 文件 ID 复用：删除标记 + ctime/btime/type 检查；无法确认时按新文件处理（不得复用旧哈希/旧候选）。
- 保护/排除路径的索引记录必须带 protection 标记；UI 不返回敏感文件内容，只返回必要计数/原因。
- 事务边界：按卷/目录批次写入；generation 提交原子切换；失败/取消保留上一 generation；清理/隔离成功 bump generation 使旧计划失效（现有机制保留）。

## 3. SQLite 迁移方案

| 步骤 | 内容 | 回滚/兼容 |
|---|---|---|
| M0 | 当前 schema：保留 `cleanup_scan_snapshots` 展示 JSON、settings/protections/history/quarantine | 现有 SQLite migration 框架已存在（additive tables） |
| M1 | 新增表：`cleanup_index_volumes / index_dirs / index_files / index_dir_aggregates / index_generations / index_change_cursors / index_content_cache(可选) / index_dirty_dirs`；索引写入器开关，默认仅新扫描写索引，旧展示快照继续写（双写过渡） | 删除新表即可回退；旧数据不动 |
| M2 | disk/large/dupes 改为从索引读（保留“重建索引”全量）；`cleanup_scan_snapshots` 改为写入索引摘要视图 | 功能开关 `index_enabled`；失败回退直接扫描 |
| M3 | macOS FSEvents / Windows USN cursor 表启用；增量刷新用 generation 差异 | 删除 cursor → 强制全量 |
| M4 | 开发/智能/应用派生接索引 + 规则引擎版本化 | 无数据结构破坏；逐步替换模块 |

**迁移原则**：只增表/加可为空字段；ALT E R 与原 migration 风格一致；不删除旧表直到新链路稳定一个版本；写入批量 + WAL + busy_timeout；启动时校验 schema version 与索引完整性，不完整标记 `index_partial` 并安排重建；提供“清空索引/按卷重建” UI 与卸载清理。

## 4. 容量与性能（需 R9.2 benchmark 验证）

- 估算：1M 文件 ≈ 250–500 MB SQLite（含索引/name/元数据），5M 文件 ≈ 1.5–2.5 GB；需用真实基准校准，禁止未测就承诺。
- 扫描写入目标：进入索引的写入不能成为新瓶颈（批量事务；索引写入 RT ≤ 总扫描 wall 的 10–15%，否则异步/分片）。
- 目录聚合：增量更新只改受影响祖先路径（有界深度），避免全树重算；大目录（>10 万子项）分页读取。
- 清理/退化：保留最近 N 代或按时间/大小阈值 prune；解绑/卸载磁盘清除对应卷索引；卸载应用清理索引（可选）。

## 5. 兼容现有 UI 字段

- 保留 `ScanSnapshot / Project / Candidate / AssetView / WorktreeInfo / DiskNodeView / LargeFile / DupGroup / SmartItem / AppInfo` 的 IPC 形态，内部由索引查询生成；新增字段全部 `#[serde(default)]`，避免前端大改。
- 现有 `generation`、`stale`、`historical`、`incomplete/partial` 语义保留；新增 `data_quality/confidence` 与 `accounting_basis`。
- 大列表必须分页/摘要接口（复用 R8 的 `smart_summary` 思路扩展到 dev/disk/large/dupes），避免整份 JSON IPC。
