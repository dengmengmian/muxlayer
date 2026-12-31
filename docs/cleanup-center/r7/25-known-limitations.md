# R7 已知限制与发布边界（Final Candidate）

## 1. 上轮 6 项非阻塞 Low（逐项复核保留）

| ID | 限制 | 影响范围 | 保留原因 | 对应测试/证据 |
|---|---|---|---|---|
| L1 | 共享扫描快照仅记录 ≥256 KiB 文件；低于阈值的大文件/重复文件请求返回 `SNAPSHOT_COVERAGE_INSUFFICIENT` 并诚实回退直扫 | 小文件不进入快照复用量化；不影响全盘扫描统计/完整性 | 控制快照体积与内存/DB 膨胀；覆盖报告 UI 明示“快照记录 256 KB 以上文件” | R7-SCOPE 33/33；R5-LARGE/DUPES；`snapshot.rs` 阈值测试 |
| L2 | “未归属空间”采用卷已用空间减已归属占用，为近似口径（真实全盘 61.7–62.8 GB） | 仅信息展示，不用于清理决策 | APFS 元数据/系统隐藏占用无法精确归属 | R7-REAL 22/22；`disk.rs` 测试 |
| L3 | 增量刷新更新 `recorded_files/version/refreshed_at_ms` 并 bump generation，`files_total/dirs_total/total_*_bytes` 保持基准全量扫描口径直至下一次全量扫描；UI 显示刷新时间/版本并标注聚合口径 | 刷新后列表/派生视图 stale、重扫；聚合总数不是实时增量重算 | 避免硬链接/小文件/包内目录口径漂移造成错误清理决策；执行清理前仍重新校验身份/哈希/最后副本 | R7-REFRESH 16/16；`snapshot.rs`/`diskj.rs` 测试 |
| L4 | 磁盘导航树上限 `tree_node_limit=1,000,000`（目录/包/挂载叶节点）。**语义澄清（最终审计修正）**：该上限只限制导航树 `nodes` 物化；底层遍历/统计/快照文件记录仍完整（detached `WalkedDir` 聚合），`coverage.complete=true` 表示遍历统计完整，同时 `coverage.tree_truncated/tree_nodes_omitted` 如实计数并在 CoverageCard 显示警告（“忽略 N 个节点仅计数，扫描统计与快照完整”）。导航树截断**不会**设置 `partial_reason=node_limit_truncated`，快照仍可被大文件/重复文件复用；`validate_snapshot`/`plan_incremental_refresh` 中该 reason 分支为保留防御（当前不可达）。`SnapshotBuilder.record_limit=4,000,000` 记录上限独立产生 `snapshot_record_limit_truncated`、`complete=false`，UI 明示且快照拒绝复用。真实全盘 ~807k–818k 目录未触发导航上限 | 超大机器导航树可能截断（统计/快照文件记录完整；UI 有明确警告与省略计数）；大文件/重复文件仍覆盖完整遍历记录 | 资源安全上限，避免无限 UI 树内存；不通过无限提高上限掩盖问题；扫描统计、快照存储、导航物化、UI 渲染四者解耦 | core `r7_node_limit_refresh_test`（遍历统计不截断、导航 4/7 省略、记录上限 PARTIAL 拒绝复用、多根取消、权限/根变化）；R7-SCOPE 33/33；PERF 30k/150k/500k |
| L5 | 应用元数据（路径大小/签名/probe）按 bundle 目录 mtime+inode 缓存；若应用原地更新不改变 bundle 目录 mtime，可能陈旧直到 TTL/重启（mdls 5s TTL 且不缓存 None） | 应用信息/大小可能短暂陈旧；不影响卸载/保护判断（选择/执行前重新验证） | 避免每次重生 codesign/mdls；提供手动刷新 | `platform.rs`/`apps_api.rs` 测试；R3 87/87；`cleanup_r7_test` |
| L6 | 对已存在路径的排除项 canonicalize 到真实目标（符号链接排除会排除目标真实目录，比词法更严格而不漏排除）；用户 scope 最多 20 根 / 100 排除，policy 排除优先占用 100 配额 | 符号链接别名排除可能影响目标目录；范围/排除数量受限并 UI 明示 | 防止 `/tmp` 别名/大小写绕过；保证至少保护 policy 排除 | `scope.rs`/`scope_api.rs` 测试；R7-SCOPE 33/33；负控 |

## 2. 最终独立审计披露的非阻塞 Low/Medium（已如实记录，无 Critical/High/Required Medium）

| ID | 级别 | 发现 | 影响与为何不阻断 | 后续修复方向 |
|---|---|---|---|---|
| L7 | Medium(非阻塞) | `ScanScope.exclusions` 只进入 `resolved.exclusions`/覆盖展示，不进入 `ProtectionPolicy`；大文件/重复文件直扫回退 `LargeScanOptions`/`scan_duplicates_resolved_roots` 不接收该字段，计划创建/执行只检查 `policy.is_excluded` | 正常 UI 唯一入口（设置/管理页添加排除项）通过 `protectionsAdd("exclude")` 写入 ProtectionPolicy，CROSS-01/R7-SCOPE 33/33 已验收共享规则生效；仅通过 API/旧 saved scope JSON 直接写 `ScanScope.exclusions` 且未建 policy 规则的边界路径可能在直扫回退/计划校验漏排除（仍不会删除最后有效副本，隔离可恢复）。属于 API 契约不一致，非日常 UI 路径 | 将 resolved.exclusions 并入 ProtectionPolicy 或在 large/dupes/plan 显式检查；需要新构建与重跑对应验收，留待后续 |
| L8 | Medium(非阻塞) | 增量刷新提交前不调用 `validate_snapshot`；`plan_incremental_refresh` 接受 `permission_partial`/`io_errors_partial`，mtime 未变目录不验证权限恢复；`validate_snapshot` 权限变化仅检查前 16 个 denied samples（样本上限 100） | 不会产生假 complete：原快照保持 partial；若权限恢复后刷新仍成功但复用校验可能返回 `PERMISSION_CHANGED`（拒绝复用）；遗漏后面 denied 目录恢复只会继续按 partial 复用、不会假报完整。用户可重新全量扫描 | 刷新提交前/权限状态变更时重新 validate，遍历全部 denied_samples |
| L9 | Low | 增量 metadata 刷新对 mtime 未变目录仅重 stat 已记录文件；低于 256 KiB 未记录文件原地增长到超过阈值不会被发现 | 刷新后快照仍 complete，可能直到下一次全量扫描才在大文件列表出现该新大文件；不影响清理安全（无自动清理建议），用户可重扫 | 对未记录小文件按目录大小变化/定期全量复核 |
| L10 | Low | ① `scan_refresh_subtree` 用刷新时当前路径 `st_dev`，若刷新前外接卷挂载到该子树目录会被遍历并 splice 且无 mount_point/partial 标记；root 刷新 coverage 的 permission/skip 计数可能叠加旧值；② 应用/残留计划的 `scan_identity=None`（执行期仍校验计划目标身份/恢复可恢复）；③ `save_settings` 多 setting 逐条提交非单事务；④ Smart 扫描取消在 `~/.Trash` 遍历阶段可能延迟；⑤ Disk 页“增量刷新/取消”按钮在 scanning/refreshing 时未禁用（后端拒绝并保留快照） | 均为边界/低概率/有后端兜底；无错误删除/不可恢复路径；不改变已验证的 UI 主路径安全 | 后续收紧子树 dev/mount 校验、单事务设置写、Trash 遍历取消轮询、按钮禁用 |
| L11 | Low | 生产 sentinel 的外部并行进程归属为**路径类别聚合**：只要检测到任意外部 MuxLayer 进程，就排除 production runtime markers（WebKit/Caches/Preferences/HTTPStorages/SavedApplicationState）的变化，不按具体写入 PID 追踪；生产 AppSupport/DB 与所有 test-ID 路径始终严格 | 仅当外部并行生产进程活跃时可能放过测试构建误写 production runtime 目录（测试构建使用隔离 bundle ID，CROSSMOD/REAL sentinel 与 test-ID 清理独立验证）；不豁免 DB/AppSupport | 后续可按 PID 打开文件/归属追踪 |
| L12 | Low | 验收脚本残留弱断言：`s_r7_scope.py` 部分结果条件用 `or`/`"排除" in txt`（范围栏自带“排除 N 项”）；`s_r7_real.py` 仅断言“扫描覆盖报告”存在（`reused=True` 仅记录于 result detail，未锁定断言）；`s_r23_rust.py` 文件数/构建锁 `or`；`s_cross_module_r7.py` 含 `or "Scan"`；`s_visual_full.py` E2 长英文警告依赖截图目视（最终已把 E2/关键视觉截图如需但未重跑脚本） | 已有 1546 条检查与最终全矩阵 PASS，关键安全/负控断言均强；上述弱点可能放过对应回归但本次产品实现与 metrics/detail 均验证通过；不虚报已验证项 | 后续修复脚本断言并重跑受影响场景（会改变 manifest 绑定，需重新冻结候选） |

| L13 | Low | `coverage.partial_reason` 优先级使权限/IO partial 与 `special_path_skipped` 同时存在时只显示权限/IO；此时 `validate_snapshot` 按 permission/io partial 允许复用（仍为 partial、不假报完整），special 跳过信息仍保留在 `coverage.special_path_skips`/totals | 不会假报完整或产生错误删除；special 路径未进入快照/计划，仅 partial_reason 展示被权限/IO 掩盖 | 后续合并原因列表或独立 flag；已在 05/本文件披露 |

## 3. 操作边界（非缺陷）
- 隔离区永久清除分页批量（每页 200、后端每批最多 500）；UI 全选当前页/加载更多/批次进度；Q-01 已覆盖 >500 active entries 分批执行与历史/占用一致性。
- 用户 scope 最多 20 根 / 100 排除；policy 排除优先占用 100 配额。
- UI 侧“添加排除项”以及已保存保护规则由 ProtectionPolicy 生效；`ScanScope.exclusions` API 直写问题见 L7。
- `LONG_RUNNING_STABILITY = DEFERRED_BY_USER`（仅 30 分钟连续长稳）；短周期资源回收/取消/重复刷新/性能验收全部 PASS。

## 4. 范围/资格边界
- `WINDOWS_QUALIFICATION = OUT_OF_SCOPE`、`LINUX_QUALIFICATION = OUT_OF_SCOPE`；仅 macOS 工程实施收口。
- 未请求/授予 Full Disk Access 等额外权限；权限不足目录如实显示 `permission_partial`；真实外接卷未做硬件级扫描验收；单用户单机验证，多用户/多卷环境未测试。
- 正式发布资格：`OVERALL_RELEASE_READINESS = NOT_READY`（未签名 Developer ID、未公证、Updater 私钥未配置、未生成正式发布安装包、未替换 `/Applications/MuxLayer.app`、未 push/tag/release）。此限制不阻塞本地 Cleanup Center 工程模块关闭。

## 5. 历史锁屏阻塞（已解除）
上轮 2026-12-30 01:05 macOS 锁屏阻塞已解除；当前无 BLOCKED 项。历史记录保留于 `pre-final-summary.json` 与 `21-defect-ledger.md`。
