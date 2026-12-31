# 22 独立复审记录（Batch A.1）

复审方式：独立子代理（未参与实现，只读；工具读取 `git diff`、相关源码与既有测试，不修改文件）。复审对象为 Batch A.1 工作区候选（含 `muxlayer-index` schema v2/v3 与 staging 分块构建、`unified.rs` 协调器、前端 store、Windows 脚本）。属于本会话内独立 Agent 复审，不等同第三方人工评审。

## 复审确认的问题与修复

| # | 级别 | 问题（摘要） | 处理 | 回归/状态 |
|---|---|---|---|---|
| 1 | P0 | Windows watcher：每次轮询重建 RDCW 句柄存在间隙且忽略 cancel 后的结果；USN `next_usn` 未读记录即推进 cursor；RDCW 非持久却跨重启复用空增量；`tracked > next_usn` / journal 更换未判失效；cursor journal_kind 硬编码 fsevents | 重写 `WindowsChangeWatcher`：USN 从 tracked cursor 实际 `read_changes` 才推进；记录存在而无 RDCW 事件 → `lost`；重启从持久 cursor 重放，有未读记录/连续性不成立 → `resumed=false`；USN 不可用持续报告 `continuity_guaranteed=false`（协调器每次强制全量）；journal_kind 按平台写入（`usn`/`fsevents`）；`cursor` 仅在 >0 时持久化。 | 源码修复；**未在 Windows 编译/运行**（bundled SQLite 交叉受限），状态 PARTIAL/BLOCKED |
| 2 | P1 | staging 重建后增量根身份校验用公开 fingerprint 查 `index_directories`（行以 storage key 存储），`stored=None` 静默跳过 | 在身份校验前计算 `data_scope` 并用它查询 | 新增 `staging_rebuild_then_root_identity_change_forces_full_rescan` PASS |
| 3 | P1 | `table_exists_dir` 把 storage key 传给 `resolve_dir_path`（期望公开 fingerprint），staging 后恒 false 导致每次文件事件递归整树 | 改传 `self.scope`（公开 fingerprint，由查询层解析 storage key） | 代码修复 + staging 增量用例（`full_rebuild_publishes_via_staging_key_and_reclaims_old_rows` 中 staging 后增量 PASS） |
| 4 | P1 | 无变化快速路径未检查 coverage partial，直接 completed | 将 `coverage_partial` 计算提前，快速路径在 partial 时返回 `partial`（PARTIAL_COVERAGE） | 逻辑修复；前端 partial 测试覆盖；无 GUI 测试 |
| 5 | P1 | 增量刷新 unreadable_dirs>0 仍返回 completed（旧 coverage 为 complete） | `SyncOutcome.coverage` 通过 `apply_incremental_coverage` 标记 `partial` + `incremental_unreadable_dirs`；协调器统一按 coverage 判 partial | 新增 `incremental_unreadable_directory_marks_coverage_partial` PASS |
| 6 | P1 | `settings.dev_roots` 非空时 coordinator 传入的 resolved scope/排除被忽略 | `dev_scan_plan_with`：resolved override 存在时以统一解析范围/排除为准；仅无 override 时保留旧 `dev_roots` 行为 | 代码修复（Tauri 编译 + 既有测试）；无单独 dev_roots+override 测试 |
| 7 | P2 | 分块提交取消残留；旧公开键孤儿回收；active_generation=0 半成品可被显式查询；prune 看不到 inactive scope | `load_scope`/`list_scopes` 过滤 active>0；`cleanup_staging_keys` 回收 active 指向其他键时遗留的公开键行；prune_stale_scopes 改为枚举含 inactive 的同根/嵌套 scope | 新增 `delete_scope_data_removes_staging_keyed_scope_rows` PASS；staging 取消残留仍由下次构建 begin 分块清理（不可见） |
| 8 | P2 | `verify_healthy` 结构检查过弱；缺损坏自愈；`verify_healthy_deep` 无生产入口 | 结构检查要求全部索引表存在 + 关键列可读；`open_or_recover` 将 `no such table/column` 视为可恢复；`ensure_deferred_indexes` 打开时自愈缺失索引；保留并测试 `verify_healthy_deep` | 新增/强化测试：`deferred_indexes_are_restored_after_aborted_build_and_missing_indexes_heal_on_open` PASS；运行期自动重建钩子仍为 OPEN（R9-050） |
| 9 | P2 | `filesObserved` 误用 walk.entries；post-incremental 丢失 full walk；增量 unreadable 未计入 errors | 新增 `entriesObserved`，`filesObserved = walk.files`；full walk 在 post 增量后保留；`indexErrors = walk.errors + unreadable_dirs` | 代码修复，TS 类型更新 |
| 10 | P2 | 调用方 `coverage_json` 同名键可覆盖实测字段伪造 complete | 合并改为“实测字段覆盖调用方”，调用方只作附加元数据 | 新增 `caller_coverage_json_cannot_forge_complete_over_measured_partial` PASS |
| 11 | P2 | watcher 首次 arm 失败后永久不重试 | `ensure_watcher` 移除失败占位并重试；失败再注册占位 | 代码修复；测试 `watcher_unavailable...` 适配重试语义 |
| 12 | P2 | single-flight 检查与状态写入非原子，两个并发 start 可同时启动 | 在同一 `unified` 锁内完成检查 + `Some(initial)` 占位后才释放；再 register_cancel/spawn | 代码修复；无并发压力测试 |
| 13 | P2 | 嵌套 roots 折叠后旧子 scope/watcher 不清理 | `prune_stale_scopes` 按当前 outermost roots 删除同根旧 fingerprint 与嵌套旧 scope（含 inactive） | 代码修复 + overlapping Tauri 测试 |
| 14 | P3 | `deferred_indexes_are_restored_after_aborted_build` 走 staging 分支未真正 drop，证明力不足；`incremental-validation.ps1` 注释夸大 RDCW 测试 | 测试改为显式删除索引后重开验证自愈 + 覆盖 abort；脚本注释改为真实覆盖范围 | 已修 |
| Q1 | 疑问 | `canonical_scopes` 仅按 root 包含关系去重，未考虑 exclusions 差异 | 保留当前产品语义并记录限制（父子 scope 有不同排除时可能丢失内层补充数据）；需要 A.2 明确产品契约 | 文档记录（12 节） |
| Q2 | 疑问 | 多进程同时构建同 scope staging key 冲突 | staging key 加入 PID + 纳秒 + 进程内序号；仍假定应用单实例为常态 | 代码加固 |
| Q3 | 疑问 | `dev_roots` 与 unified scope 权威关系 | resolved override 存在时统一范围优先；仅在无 override（独立 dev 调用）时沿用旧 `dev_roots` | 见 #6 |
| Q4 | 疑问 | 旧库无 coverage 时增量按 complete 处理 | `sync_scope` 检测 `has_coverage`，缺失时强制一次全量校准（`coverage_missing_recalibration`） | 代码修复；新库测试均带 coverage |

## 复审后复验

- `muxlayer-index`：4 unit + 24 incremental + **18** index integration = **46 passed**（新增 root identity/staging、incremental partial coverage、伪造 coverage 拒绝、staging scope 删除、索引自愈）。
- Tauri `cleanup_r9_unified_test`：**5 passed**（重启恢复与 watcher 重试语义按新安全契约调整：无有效游标时全量校准，仍保持快照一致）。
- 前端 `tsc --noEmit` PASS；前端相关子集 35 passed（全量 82 files/1143 早先运行通过，之后仅新增可选类型字段）。
- `muxlayer-cleanup`：228 passed（未改该 crate）。
- Windows：修复仅源码；index/Tauri 交叉编译仍 BLOCKED，真机 BLOCKED。
