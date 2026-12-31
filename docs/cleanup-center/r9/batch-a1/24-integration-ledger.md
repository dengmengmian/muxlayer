# 24 集成台账

| 文件/模块 | 变更 | 依赖 | 验证 |
|---|---|---|---|
| `crates/muxlayer-index/src/schema.rs` | v2 索引裁剪、v3 storage_key、延迟索引 SQL | — | index tests、迁移测试 |
| `crates/muxlayer-index/src/writer.rs` | staging key、分块提交、延迟建索引、目录 fast-path、删除分块、elapsed、profile 计时 | schema | index tests、bench |
| `crates/muxlayer-index/src/query.rs` | `data_scope_key` 解析、`canonical_scopes` | schema v3 | index tests、Tauri overlap test |
| `crates/muxlayer-index/src/incremental.rs` | public scope 与 data_scope 分离（generation/cursor/scope 更新用 public；数据表用 storage key） | schema v3 | incremental 24 tests |
| `crates/muxlayer-index/src/sync.rs` | `CoverageContext/Record`、错误收集、排除计数、真实 coverage_json、`load_coverage`、walker 级错误兜底 | writer/inventory | index coverage tests |
| `crates/muxlayer-index/src/db.rs` + `schema::integrity_ok` | 快速结构校验 + `verify_healthy_deep` | — | crash bench、corrupt test |
| `crates/muxlayer-index/src/watcher.rs` | `WindowsChangeWatcher`（cfg windows） | muxlayer-cleanup windows notify/usn | 未在本机编译（BLOCKED） |
| `src-tauri/src/cleanup/unified.rs` | watcher 可用性、范围排除、coverage、metrics、并发模块、无变化复用、partial、single-flight 范围、canonical 汇总、批处理事件过滤 | index/manager/modules | Tauri 5 tests |
| `src-tauri/src/cleanup/manager.rs` | `start_scan_with_resolved`、`dev_scan_reusable` | scope | Tauri compile/tests |
| `src-tauri/src/cleanup/smart_api.rs` | `start_smart_scan_scoped` 注入 scope 排除策略 | scope_api | Tauri compile |
| `src/store/cleanupScan.ts` / `cleanupUnifiedApi.ts` / `OverviewPage.tsx` | partial 状态、流式模块刷新、类型扩展、partial 提示 | Tauri JSON | tsc + vitest 66 |
| `scripts/cleanup-engine-audit/windows/*` | Windows 验收脚本与分析文档 | PowerShell 5+ | 未执行（无 Windows 主机） |
