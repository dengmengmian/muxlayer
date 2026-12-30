# 能力矩阵（R7 最终实现 vs 最终证据）

| 能力 | 实现位置 | 状态 | 最终证据 |
|---|---|---|---|
| 统一 ScanScope（EntireMac/Home/Volumes/Directories/Exclusions） | `scope.rs`、`scope_api.rs`、`ScanScopeSelector.tsx`、`SettingsPage.tsx` | 已实现并真实验收 | R7-SCOPE 33/33 Debug+Release；R1 Scope 场景 |
| 默认整个 Mac | `scope_api.rs` 默认 EntireMac、Disk/Overview UX | 已实现并真实验收 | R7-SCOPE-01、R7-REAL 22/22、R7-VISUAL 13/13 |
| 卷发现与跳过分类（内部/外接/网络/虚拟/Time Machine/system） | `scope.rs::discover_volumes`、`disk.rs` | 已实现 | R7-SCOPE、真实全盘 1/14 卷披露 |
| APFS 卷组/firmlink/挂载边界去重 + visited inode | `disk.rs` | 已实现 + 测试 | core tests；真实全盘统计 |
| 云占位 `SF_DATALESS` 保护 | `fsmeta.rs::is_dataless`、`dupes.rs`/`large.rs` | 已实现 + 测试 | core 云占位测试；R7-REAL 73,051 占位未读取 |
| 非 UTF-8 路径保护 | `disk.rs`/`snapshot.rs` 跳过计数；`fileplans.rs`/`fileops_unix.rs` 拒绝 | 已实现 + 测试 | `NON_UTF8_PATH_IDENTITY_PASS` 测试；R7-SCOPE |
| 共享扫描快照（>=256KiB 文件、flags/coverage/meta、Arc+RwLock、generation） | `snapshot.rs`、`disk.rs` SnapshotBuilder、`shared.rs` | 已实现 + 真实全盘复用 | R7-SCOPE/REAL large/dupes `reused=true` |
| 节点上限解耦（`tree_node_limit` 只省略导航树节点并用 `tree_truncated/tree_nodes_omitted`+UI 警告披露；遍历统计与快照记录完整；`record_limit` 4M 记录上限独立 PARTIAL 且拒绝复用） | `disk.rs`、`snapshot.rs`、`types.rs`、`CoverageCard.tsx` | 已实现 + 边界测试 | `r7_node_limit_refresh_test`；R7-SCOPE 33/33；PERF 500k；最终审计修正 L4 |
| 增量刷新（单飞、根替换/非根 tombstone、取消、`try_write`、CAS `scan_id+generation`、scope 刷新闸门） | `snapshot.rs`、`diskj.rs`、`scope_api.rs`、`cleanupDisk.ts` | 已实现 + 验收 | R7-REFRESH 16/16；240k 刷新 delta 0.1 MiB、cancel 538/559ms |
| 磁盘/大文件/重复文件共享快照复用 | `diskj.rs`、`largej.rs`、`dupesj.rs` | 已实现 | R7-PERF 30k/150k/500k；R7-REAL |
| 重复文件完整判定（大小→候选指纹→SHA-256→逐字节/内容确认；最后有效副本/云占位/硬链保护） | `dupes.rs`、`dupesj.rs`、`fileplans.rs` | 已实现 + 负控 | R5-DUP 66/66、R7-REAL、fault injection 10/10、last-copy 负控 |
| 扫描身份校验与计划过期 | `fileplans.rs` ScanIdentity、`closure_fault_tests` | 已实现 | R5-LARGE/DUP 场景；`closure_fault_tests` 8/8 |
| 隔离与恢复状态机（journal/restoring/recovery_required/lazy reconcile） | `fileplans.rs`、`store.rs`、`QuarantinePage.tsx`、`HistoryPage.tsx` | 已实现 + 故障注入 | Q-01 21/25、故障注入 10/10、`cleanup_r7_test` 8/8 |
| 数据库一致性/迁移/恢复 | `store.rs`、`apps_api.rs`、`scope_api.rs` | 已实现 + 故障注入 | `FAULT_INJECTION_PASS`、`DATABASE_CONSISTENCY=PASS` |
| 应用卸载（运行中/系统/共享保护、关联残留、deep/normal、测试 app 真实卸载/恢复） | `apps_api.rs`、R3 scripts | 已实现 + 验收 | R3 87/87 Debug+Release |
| 智能/系统清理（缓存/日志/临时/残留/构建产物、建议与执行一致性） | `smart_api.rs`、`SmartCleanupPage.tsx` | 已实现 + 验收 | R4 75/75；Smart cancel |
| 开发者清理（项目发现/Git/Worktree/Rust/多语言缓存/保护/重建） | `dev_*`、`DevCleanupPage.tsx`；core/Tauri 测试 | 已实现 + 隔离 Lab 验收 | R2.3 22/23/27/15、REAL-01 21/21；`rust_profile_test` |
| R6 只读启动项诊断 + 焦点恢复 | `startup.rs`、`StartupPage.tsx` | 已实现 + 验收 | R6 31/31 Debug+Release；`R6_02_RELEASE_FOCUS_RECOVERY_PASS` |
| i18n/错误本地化（无 raw error/reason、深色浅色、zh/en、长文本/小窗口） | `cleanupFormat.ts`、`messages/cleanup.ts`、各页面 | 已实现 | R7-VISUAL 13/13；UI-01 17/17；vitest 1102 |
| 跨模块一致性（large/dupes/plan/quarantine/history/exclusion/settings） | `cleanupR3.ts`、`FilePlanDialog.tsx`、`cleanupDisk.ts` | 已实现 | CROSS-01 25/25；R7-CROSSMOD 12/12 |
| 隔离验收基础设施（templates/manifest/verify/envelope/外部生产进程归属） | `scripts/cleanup-acceptance/` | 已实现 | 84 场景 manifest；`verify_final_evidence.py` VERIFY_OK |
| Windows/Linux 支持 | — | OUT_OF_SCOPE | — |
