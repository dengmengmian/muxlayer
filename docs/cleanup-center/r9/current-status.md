# MuxLayer Cleanup Engine R9 — 执行台账与状态

- 更新日期：2026-12-31
- 基线：`main` `4fba70c`（含 R8 与 R9 Master Audit 资产；审计基线 `f5f870c`）
- 工作分支：`cleanup-engine-r9`
- Rust 测试：`RUSTC_WRAPPER= CARGO_INCREMENTAL=0 cargo test -p muxlayer-cleanup --offline --no-fail-fast` → **213 passed / 0 failed**
- 前端验证：`./node_modules/.bin/tsc --noEmit` 通过；`vitest run src/pages/cleanup/R8Fixes.test.tsx src/types/cleanup.test.ts` → 10 passed
- Windows 编译：`CARGO_BUILD_RUSTC_WRAPPER="" CARGO_INCREMENTAL=0 cargo check -p muxlayer-cleanup --target x86_64-pc-windows-msvc --offline` → **通过（0 error）**
- 本地 main 集成：**未合并**（未达到 R9 完整集成条件）
- 远端 push/tag/release：**未执行**（本轮要求）

> 本轮为 R9.0 部分完成，不是 R9 Final 完整完成。未完成项目已明确标记，禁止视为已通过。

## 阶段状态

| 阶段 | 状态 | 说明 |
|---|---|---|
| R9.0 测试基线 | PARTIAL | 6 个失败 target 全部修复；测试命令显式隔离 sccache 包装器；多工具链 1.94/1.95 本机缺失，显式 skip；pnpm 隔离 HOME 无 corepack 缓存，显式 skip |
| R9.0 Cargo 1.98 split build-dir | FIXED | `.cargo-build-lock` / `.cargo-lock` / `.cargo-artifact-lock` 全量识别与锁探测；cleanup/rebuild 回归通过 |
| R9.0 高风险规则 | PARTIAL | Git 跟踪 node_modules 已保护；cleanable=false 归零 reclaimable；构建目录按生态证据分类；protected_bytes 口径拆分 |
| R9.0 Windows 编译基础 | PARTIAL | 15 个编译错误清零；Windows 原生身份/分配大小/执行/隔离仍未实现 |
| R9.0 SQLite / FSEvents / USN 验证 | NOT_EXECUTED | 未执行 |
| R9.1 双平台原生扫描引擎 | NOT_EXECUTED | 仅完成局部规则/统计修复 |
| R9.2 持久化索引与增量 | NOT_EXECUTED | 未执行 |
| R9.3 空间计量引擎 | PARTIAL | 局部字段语义修正；APFS clone / 统一 Accounting 模型未实现 |
| R9.4 规则引擎与覆盖 | NOT_EXECUTED（仅 R9-022 局部修复） | 未执行 |
| R9.5 安全执行与恢复 | NOT_EXECUTED | Windows 执行仍为非 Unix stub；Unix 安全链保留 |
| R9.6 应用卸载与归属 | NOT_EXECUTED | 未执行 |
| R9.7 重复文件引擎 | PARTIAL | 硬链接漏报修复；缓存/并行/clone 未实现 |
| R9.8 Desktop 接入 | NOT_EXECUTED | 仅重复文件硬链接别名展示 |
| R9 Final | NOT_EXECUTED | 独立复审、真机 Desktop 验收、本地 main 集成未完成 |

## 已修复问题

- R9-005：Cargo 1.98 split build-dir 完全无候选
- R9-016：重复文件硬链接内容副本漏报
- R9-022：Git 跟踪 node_modules 仍可清理
- 局部：R9-011 / R9-013 / R9-025 / R9-001 / R9-027
