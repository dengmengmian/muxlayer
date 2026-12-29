# Cleanup Center R7 文档索引

- 执行结论与机器可读摘要：`00-executive-summary.md`、`final-gates.json`
- 基线与差距审计：`01-baseline-and-gap-audit.md`、`02-capability-matrix.md`
- 内存：`03-memory-root-cause-and-remediation.md`
- 全盘范围/卷/权限：`05-full-disk-scope-and-permissions.md`
- 共享扫描架构/缓存/增量：`07-shared-scan-architecture-and-cache.md`
- 产品体验：`09-product-ux.md`、`26-user-guide.md`
- 文件安全与 DB 一致性：`10-filesystem-safety-and-database-consistency.md`
- 测试隔离与验收完整性：`12-test-isolation-and-acceptance-integrity.md`
- 性能对比：`14-performance-comparison.md`
- 真实 Mac 全盘只读：`15-real-mac-full-disk.md`
- Debug/Release 验收与阻塞：`16-debug-release-acceptance.md`
- 独立审计：`20-independent-review.md`
- 缺陷账本：`21-defect-ledger.md`
- 最终候选与集成：`22-final-candidate-and-integration.md`
- 资源清理：`24-cleanup-ledger.md`
- 已知限制：`25-known-limitations.md`
- 证据摘要：`evidence/pre-final-summary.json`、`evidence/screenshots/`

开发过程账本（gitignored）：`docs/dev/cleanup-center-r7/`（progress / defect / candidate / cleanup 等）。

可复现验收工具（tracked）：`scripts/cleanup-acceptance/`（含 `build_tools.sh`、`r7env.sh`、`r7lib.py`、`s_r7_*.py`、历史 `s_*.py`、R2.3 生成器与 Swift AX 工具源）。

## 当前状态提醒

- 最终产品候选：`30c06bff0062907203033c70f0bab62cdf3cd7b8`，Debug `4954fb2a…`，Release `8a89cd2f…`；工程/自动化测试全通过。
- **未合入本地 main**（main 保持 `ffe7099`），分支/worktree 因未合入保留。
- 最终候选 GUI 验收被 2026-12-30 01:05 的 macOS 锁屏外部阻塞；pre-final Debug 有 Scope 33/33、Memory 13/13、Real full-disk 20/21（脚本唯一阶段检测 bug 已修但未重跑）证据；Release 完整验收与历史矩阵未完成。
- `CLEANUP_CENTER_R7_CLOSURE = NOT_CLOSED`，`CLEANUP_CENTER_OVERALL_CLOSURE = NOT_CLOSED`，`CLEANUP_MACOS_DAILY_USE_READINESS = NOT_READY`；解锁后按 `22-final-candidate-and-integration.md` §4 继续。
