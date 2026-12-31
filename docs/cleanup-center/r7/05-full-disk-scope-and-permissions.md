# 全盘扫描范围、卷边界与权限诊断

## 1. ScanScope 语义

- `ScanScopeKind::EntireMac`（默认）：解析 `discover_volumes()` 中 `role == "startup"` 的启动盘逻辑卷，强制根为 `/`，并把非 selectable 卷记入 `skipped_volumes` 与 warnings；不自动挂载外接/未挂载卷，不访问网络共享，不扫描 Time Machine/系统只读卷/虚拟文件系统。
- `Home`：当前真实用户 HOME（canonicalize 后校验为目录）。
- `Volumes`：仅允许 `selectable` 卷；按卷 id 匹配，重复与非法项去重/报错；空选择返回 `INVALID_SCOPE`。
- `Directories`：最多 20 个根，后端 canonicalize 校验存在、可读、非符号链接根、非网络/Time Machine 卷；父子重叠时保留父目录并去重；根与排除项合并计算 fingerprint。
- Exclusions：来自 scope 自身与 `protections.kind=exclude` 共享规则，最多 100 项（policy 排除优先占用配额）；变更使 scope fingerprint 变化并清空共享快照/必要时 bump generation。

## 2. macOS 卷与路径去重

- 挂载表缓存 TTL 1500 ms（避免高频 spawn `/sbin/mount`），解析挂载点、设备、文件系统、只读、本地/网络/虚拟/Time Machine 属性。
- 扫描器对比挂载点集合 + 根 `st_dev`；同一 APFS 卷组共用 `st_dev` 不依赖 `st_dev` 判断边界，遇到挂载点/伪卷/系统支持卷作为叶子展示但不进入。
- 已访问 `(dev, ino)` 防止 firmlink、符号链接别名重复计入；符号链接不跟随；系统元数据目录（如 `.Spotlight-V100` 等）跳过并计数。
- `/` 与 `/System/Volumes/Data` 不会同时作为根遍历；`unknown_unattributed_bytes` 仅对 EntireMac 计算（卷 used 减去已归属占用），不伪称精确。
- 云占位文件：`st_flags & SF_DATALESS (0x4000_0000)` 识别，扫描只计数不读取；大文件/重复文件跳过并标记受保护原因“云端占位文件（未下载）”，不会触发下载。
- 非 UTF-8 路径：跳过并计入 `special_path_skips`，不写 lossy 字符串进入快照/计划。

## 3. 覆盖报告与完整/部分

`ScanCoverage` 字段：scope kind/label/fingerprint、rootsScanned/rootsDisplay、volumeIds、volumesDiscovered/volumesScanned、skippedVolumes、exclusions、directoriesChecked、filesChecked、totalAllocatedBytes、totalLogicalBytes、skippedItems、permissionDeniedDirs、systemProtectedSkips、userExcludedItems、cloudPlaceholders、specialPathSkips、unknownUnattributedBytes、complete、partialReason、permissionGroups、snapshotId、snapshotMinRecordedBytes、counters。

部分原因优先级（最终实现）：`scan_cancelled` > `permission_partial` > `io_errors_partial` > `special_path_skipped`（`scan_failed` 由错误状态体现）。只有 `state=="completed" && partial_reason.is_none()` 才是 `complete=true`。导航树 `tree_node_limit` 截断只省略导航节点并披露 `tree_truncated/tree_nodes_omitted`，不产生 `partial_reason=node_limit_truncated`，不使扫描统计/快照文件记录不完整或阻止复用；快照记录上限 `snapshot_record_limit_truncated` 单独使快照 `complete=false` 且不可复用。取消/记录上限/特殊路径/失败快照不可被复用；权限受限/IO 部分快照在相同范围与权限条件未变化时可复用，并保留原 partial 状态。注意：当权限/IO partial 与 special_path_skipped 同时存在时，优先级使 `partial_reason` 仅显示权限/IO（仍为 partial、不假报完整）；若此时快照被复用，special-path 跳过信息仍在 coverage/totals 中保留，该掩蔽细节见 `25-known-limitations.md` L13。

## 4. 权限分类与 FDA

`classify_permission_denied(path, home, kind)` 分类：`privacy_protected` / `system_protected` / `permission_denied` / `not_found` / `io_error`，记录分组计数与最多 12 个示例（总样本最多 100 个用于权限变化检测）。UI 分组展示并只提供“打开完全磁盘访问设置”（`/usr/bin/open` 跳转系统设置 PRIVACY 面板），不读 TCC、不改权限、不调用 sfltool，也不把任意错误归因于 FDA。没有 FDA 时扫描可访问内容并诚实显示部分结果。

## 5. 扫描与清理权限分离

- 扫描元数据可读 ≠ 可清理：磁盘分析只读、无清理入口；大文件受保护规则/活跃应用/构建/共享数据/排除限制；重复文件最后副本保护、执行前身份/完整哈希/保留副本复核；计划创建使用 `try_policy_now()`，保护规则读取失败即拒绝生成计划而不是空策略放行。
- 生产构建拒绝 test-lab 路径进入 dev_roots / app_extra_dirs / protections；测试构建（compile-time `MUXLAYER_DATA_DIR_ID`）允许隔离实验路径，不把测试构建行为等同正式权限。

## 6. 真实 Mac 全盘实测（R7.8）

- 见 `15-real-mac-full-disk.md`。旧 250k 节点上限在真实 `/` 的历史行为已不再适用：最终实现导航树上限提高到 1,000,000，且遍历统计/快照文件记录与导航节点上限解耦；最终候选 Debug+Release 真实全盘 22/22 实测未触发导航截断，普通权限下存在真实不可访问目录（937，归类展示）、云占位文件 73,051 被跳过、卷列表 1 个启动卷可扫描 / 14 个挂载项发现。


## Final 补记
真实全盘只读 22/22 Debug+Release：默认 EntireMac、permission_denied 937、cloud_placeholders 73,051、skipped 938/940、卷 1/14、未归属 61.7–62.8 GB、partial_reason=permission_partial；数据保护 sentinel 0 变化。详见 `15-real-mac-full-disk.md`。


## Final 语义修正（2026-12-31 独立审计）
旧稿上文部分描述与最终代码不一致，最终语义如下：
- 导航树达到 `tree_node_limit=1,000,000` 时：`coverage.tree_truncated=true`、`tree_nodes_omitted=N`，UI 显示明确警告；底层遍历文件/目录/占用统计与快照文件记录完整，`coverage.complete=true` 仅表示遍历统计完整，**不会**设置 `partial_reason=node_limit_truncated`，也不阻止共享快照被大文件/重复文件复用（安全上限只限制 UI 导航树物化）。
- `SnapshotBuilder.record_limit=4,000,000` 记录上限：`snapshot_record_truncated=true`、`partial_reason=snapshot_record_limit_truncated`、`complete=false`，UI 明示，`validate_snapshot`/`plan_incremental_refresh` 拒绝复用；扫描统计仍为完整遍历。
- `coverage.partial_reason` 优先级：`scan_cancelled` > `permission_partial` > `io_errors_partial` > `special_path_skipped`；`scan_failed` 由错误状态体现；`validate_snapshot` 对 cancelled/record-limit/special/failed 拒绝复用，permission/io partial 在范围/权限未变时可复用并保留 partial。
旧 250k 上限在真实 `/` 触发 `node_limit_truncated` 为历史；R7 最终实现提高到 1,000,000 且解耦统计，真实全盘验收 22/22 Debug+Release 未触发导航截断（~807k–818k），见 `15-real-mac-full-disk.md`。
