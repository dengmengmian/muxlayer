# 文件系统安全与数据库一致性

## 1. 审计发现的问题与修复

| ID | 原问题 | 修复 | 验证 |
|---|---|---|---|
| SAFE-01 | 非 UTF-8 路径经 `to_string_lossy()` 后可能命中同目录合法 U+FFFD 文件，造成错误隔离/删除 | 扫描阶段跳过非 UTF-8 路径并计入 `special_path_skips`（含非 UTF-8 目录计数修复）；`create_file_plan` 拒绝含 U+FFFD/NUL/非 UTF-8 字符串路径（`SPECIAL_PATH_UNSUPPORTED`）；`quarantine_move`/`restore_quarantined` 拒绝非 UTF-8 canonical 路径 | core/Tauri 测试；APFS 无法创建非 UTF-8 名时测试条件跳过创建并保留逻辑断言 |
| SAFE-02 | 隔离/恢复/清空/历史关键 DB 写失败大量 `let _ =` 吞掉仍报成功 | `run_file_plan` 捕获明细/历史错误，汇总 `history_error` 并传播；quarantine 状态写失败标 `QUARANTINE_STATE_WRITE_FAILED`/`recovery_required`；purge 历史写失败返回 `HISTORY_DB_FAILED`；DB 连接池获取失败也记入 `history_item_errors` | `cleanup_r7_test`（只读 DB 错误传播）；文件操作故障注入矩阵未全量执行（见 25） |
| SAFE-03 | purge Err 后条目卡在 `purging`；reconcile 一律 recovery_required | purge 失败检查 quarantine 路径存在则恢复 `quarantined`/`recovery_required`；reconcile 按状态处理：moving/failed/restoring/quarantined/purging（quarantine 已消失=>purged，仍存在=>recovery_required）；错误改用 `?` 传播而非 eprintln | `cleanup_r7_test` reconcile 状态矩阵 |
| SAFE-04 | restore 无两阶段 `restoring` 状态，崩溃后无法恢复 | 恢复前写 `restoring` 意图；restore 使用 `renameat` 不覆盖目标路径；rename 后统计/状态写失败进入 `recovery_required`；恢复成功写 `restored` + 历史，失败回退/恢复明确状态 | 状态机测试；scope 验收真实隔离→恢复（恢复后原文件存在、quarantine 清空、DB=restored） |
| SAFE-05 | `policy_now()` 读保护规则失败回退空策略，可能导致用户保护全部失效 | 计划创建/执行路径改为 `try_policy_now()`；读取失败拒绝生成计划，执行时每项 `PROTECTION_UNAVAILABLE` 失败并中止，不静默空策略 | `cleanup_r7_test` protection schema 缺失中止；单测 |
| SAFE-06 | quarantine rename 后 stat/回滚失败状态错乱；lexical_under lossy lowercase；keep 每移一份重哈希 | rename 后检查失败返回 `recovery_required` 而非错误回滚；`lexical_under` 使用精确 `OsStr` 组件匹配；执行前按组校验 keep 与全部副本完整哈希+身份，移动前廉价身份检查失败才重哈希，移动后复核 keep 存在 | core 测试；scope 3 副本隔离后 alive=2 且保留副本存在 |
| PERF-03 | 重复文件缺少最终逐字节比较（旧文档虚称） | 新增第四阶段 `compare_files_verified`：1 MiB 缓冲流式逐字节比较代表副本与每份候选，前后复核身份；未通过记 unconfirmed 不成组；执行前重新复核保留副本与身份 | core `dupes_from_snapshot_matches_direct_and_does_full_byte_compare`；变异字节负控测试（修改一字节必须被检出） |
| SCOPE-04 | dupes root 禁用前缀检查在 canonicalize 之前，symlink 根可绕过 | `validate_root` 先 canonicalize 再校验禁用集合；scope 后端也拒绝符号链接根 | core 测试 |
| 审计 G | dupes 快照派生用本次错误计数覆盖快照 partial/complete/totals，权限部分快照会显示“完整扫描”；快照派生跳过点文件而直扫不跳；快照覆盖总量被重复组字节覆盖 | 派生路径保留快照 partial/complete/权限/跳过/totals，仅追加自身错误；快照复用时保留快照 totalAllocated/Logical；移除 `FILE_HIDDEN` 文件过滤与直扫一致 | 新增回归测试 `dupes_snapshot_preserves_partial_coverage_and_scanned_totals` |
| 审计 G | refresh 克隆整树且丢排除项；增量刷新 meta 汇总不更新、派生视图不 stale；生产 `scan_scope_json` 测试路径检测恒假 | refresh 从 slot 取出 Arc（`try_unwrap`）避免双树、传 scope 排除项、失败恢复；incremental 更新 totals/counts 并 bump generation 使派生视图 stale、快照绑定新 generation；sanitize 解析 JSON 过滤无效/实验目录 | `cleanup_r7_test` 真实 JSON 测试；核心测试；最终自动化全通过 |

## 2. 保留的安全链（审计 G 复核）

- 删除权限未被全盘扫描放大：内置保护集合（`/System`、`/usr` 除 `/usr/local`、`/Library`、`/private/etc`、`/Applications`、密钥/`.git`/`.ssh`/Agent 目录/自身路径等）仍生效；计划创建/执行用可失败策略；large/dupes 逐文件复查 `policy.is_protected/is_excluded`。
- 重复组最后副本：创建计划拒绝 keep 即目标/跨组/cross-group；keep 与每份副本全量 SHA-256 + 身份核验；执行初始化验证整组 keep，移动前复核，移动后确认 keep 仍存在；keep 丢失整组停止。
- 隔离：`quarantine_move` 通过 fd 复核 dev/ino/size/mtime/blocks 与目录树快照、同卷检查、`RENAME_NOREPLACE`、移动后复核与回滚；恢复不覆盖新文件；跨卷拒绝。
- 云占位：`SF_DATALESS` 仅计数不读取；dupes 建候选前跳过；large 标受保护原因“云端占位文件（未下载）”。
- 符号链接：扫描器不跟随；根符号链接拒绝；挂载表+根 `st_dev`+visited `(dev,ino)` 防跨卷/firmlink/APFS 卷组重复。

## 3. 测试证据

- `crates/muxlayer-cleanup/tests/r7_scope_snapshot_test.rs` 8/8：范围解析去重、entireMac 根、磁盘快照 coverage/exclusions/non-UTF8、large/dupes 快照与直扫一致+复用计数 0 枚举、逐字节检测变异字节、硬链接分离、云占位不读取/不分组、incremental refresh 失效、dupes partial 保真。
- `src-tauri/tests/cleanup_r7_test.rs` 4/4：生产测试路径清洗（dev_roots/app_extra_dirs/scan_scope_json/rules）、scope 默认/删除目录清洗/保留有效自定义、特殊路径计划拒绝+保护 schema 缺失中止、reconcile 状态矩阵与只读 DB 错误传播。
- 隔离真实操作（pre-final Debug R7-SCOPE）：3 副本组仅移 1 份、alive=2、保留副本仍在、DB 状态 quarantined→restored、原文件恢复、fixture 树 hash 不变。
- **未全量重放**：完整故障注入矩阵（DB 初始/journal/最终写失败、DB 锁、只读、空间不足、原目录/隔离区替换、重复恢复等）与多级负控自动化尚未在最终候选逐项执行，故 `FAULT_INJECTION` 等门禁保持 PARTIAL，不宣称已全量验证。


## Final 补记
SQLite/文件系统故障注入 10/10、`closure_fault_tests` 8/8、`cleanup_r7_test` 8/8；R2.3 RUST/NEG 场景与 R5/R6/Q 回归全部 PASS；非 UTF-8、最后有效副本、恢复冲突/崩溃恢复负控通过。详见 `final-closure.md` §3/§6 与 `final-evidence-manifest.json`。
