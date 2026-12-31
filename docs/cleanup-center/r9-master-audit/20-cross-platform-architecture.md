# 20 跨平台目标架构

## 1. 总体分层（保持 Rust 核心 + Tauri，不引入微服务/常驻守护/驱动/插件运行时）

```text
MuxLayer Desktop (React/TS + Tauri commands/events)
        │  IPC: 只传分页视图/摘要，不传整份候选/树快照
Cleanup Application Service (src-tauri/src/cleanup)
   manager / jobs / shared state / history / quarantine orchestration
        │
Cleanup Core (crates/muxlayer-cleanup)
   ├─ Scan Coordinator          有界并发、取消、进度、阶段流水
   ├─ Platform Enumerator       平台原生枚举（macOS/Win）
   ├─ File Inventory            一次枚举的流式输出/批处理
   ├─ Persistent Index (SQLite) 卷/目录/文件/聚合/代际/变更游标
   ├─ Incremental Refresh       FSEvents / USN / 兼容重扫
   ├─ Disk Accounting           logical/allocated/shared/reclaimable 口径与置信度
   ├─ Rule Engine              声明式规则 + 原生结构校验器
   ├─ Developer Asset Discovery 项目/依赖/构建产物派生（基于 Inventory）
   ├─ Application Inventory/Ownership  应用清单与归属
   ├─ Duplicate Detection       size→prehash→full hash→确认 + 缓存
   ├─ Protection Policy         只增不减、平台保护、用户规则
   ├─ Cleanup Planning          不可变计划 + 生成时/执行前复核
   ├─ Execution / Quarantine / Recovery / History
   └─ Capability Negotiation    平台能力矩阵，缺失即 unsupported/降级
        │
Platform Abstraction traits
   ├─ macOS: getattrlistbulk, FSEvents, APFS accounting, codesign/receipts, Trash/NSFileManager
   └─ Windows: FileIdBothDirectoryInfo/FindFirstFileEx, USN, NTFS accounting, Registry/MSI/AppX, Recycle Bin
```

## 2. 必须共享 vs 必须平台独立

| 共享（Rust core） | 平台独立（traits/impl） |
|---|---|
| 扫描调度/取消/进度/有界并发；文件清单模型与索引 schema；空间统一口径（logical/allocated/shared/reclaimable/confidence）；规则匹配与风险等级；保护策略（通用部分）；候选/计划/执行生命周期、历史、隔离区状态机；错误分类；资源预算；重复检测算法；归属分类模型 | 目录枚举/批量属性/文件身份/变更流（FSEvents/USN）；分配空间读取（st_blocks/AllocationSize/压缩）；系统路径与保护清单；应用发现元数据（Bundle/Receipts vs Registry/MSI/AppX/Services）；官方卸载器/Trash/回收站；权限提升与系统设置引导 |

## 3. 现有代码复用策略

| 模块 | 决定 | 理由 |
|---|---|---|
| `protection.rs`（路径规范化/glob/只增不减） | **保留并扩展** | 语义清晰、测试充分；补平台内置清单与 Windows 路径规则 |
| `fs_safety/`、`fileops/`、`tree/`（Unix fd 相对安全链） | **保留 + 抽象 trait** | macOS 已验证；Windows 另实现安全链（见 21），不得复用 stub |
| `plan.rs`/`execute.rs`/隔离恢复状态机 | **保留核心，扩展平台** | 计划不可变+双次复核+恢复状态机是正确骨架 |
| `snapshot.rs` | **重构** | 256 KiB 限制、无持久化、无事件游标；演进为持久索引层 |
| `disk.rs`/`large.rs`/`dupes.rs` 遍历 | **重构为基于 Inventory** | 三者各自枚举重复且慢；原 disk 分类可保留为视图派生 |
| `scan.rs` discovery/sizing + `rustmod`/`ecosystem` | **部分重构** | Cargo 证据链保留；消除多遍 walk，改为一次 Inventory + 规则派生；修复 1.98 build-dir；cargo metadata 聚合/缓存+静态解析降级 |
| `app.rs`/`startup.rs` | **保留 macOS 实现，抽平台 trait，补 Windows** | 现有 macOS 证据分级可用；补 receipt 文件清单、共享引用、状态细分 |
| `rules.rs` 硬编码规则 | **部分迁移到声明式规则引擎** | 简单路径/扩展名/年龄/保护规则声明化；Rust/依赖/应用归属等复杂校验保留原生 Rust |
| Windows stubs/错误默认值 | **删除并替换真实实现** | `meta_blocks=len/512` 等伪数据必须消失 |
| `proc.rs` | **保留并增强** | 超时/取消/进程组（Unix）与 Job Object（Windows） |

## 4. 关键架构原则

1. **单次枚举、单一真相源**：一次平台枚举产生 Inventory/索引；disk/large/dupes/dev/smart/apps 从同一索引派生，禁止各自全量走盘。
2. **流式优先**：扫描开始后尽早输出已发现项目/目录（不能等 discovery 9 s 才出 Skeleton）；首屏可用与后台继续索引解耦。
3. **平台能力显式协商**：`CapabilitySet` 描述 SupportsBulkEnumeration/SupportsPersistentChangeJournal/SupportsStableFileIdentity/SupportsCloneDetection/SupportsNativeTrash/SupportsOfficialUninstaller/SupportsReliableAllocationAccounting 等；缺失返回 `Unsupported`/`Estimated`，禁止伪造数据。
4. **安全先于清理**：规则只能提议候选；保护策略与执行前复核由独立模块拥有，规则不得绕过；未知归属一律保护/人工确认。
5. **可解释计量**：任何数字带 `scope + unit + confidence + generation`；区分“发现空间/可回收估算/实际释放观测”。
6. **避免过度设计**：不新增数据库服务、常驻内核扩展、语言运行时、复杂插件框架；SQLite + 现有 Rust core 足够起步；Windows 增强模式（USN）为可选，不默认依赖管理员。

## 5. 模块边界与命令流（目标）

```text
start_scan(scope, options):
  coordinator → platform.enumerate (streaming batches) → inventory/index(live) →
  rule/match + inventory derived views → generation commit → events(progress/partial)
  (disk/large/dupes/dev/smart 模块不再各自启动扫描)
incremental_refresh(scope):
  change_cursor → platform.changes → dirty dirs → re-enumerate/stat →
  index delta → new generation (rules/protection version stamped)
plan/create → revalidate from index + live identity → immutable plan
execute → per-item live revalidation → safe platform op/quarantine → history → generation bump
```
