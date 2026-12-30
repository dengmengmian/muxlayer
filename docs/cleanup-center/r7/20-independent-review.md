# 独立审计与复核

## 1. 历史独立审计（R7 实施与收口）
| 审计 | 范围 | 关键发现/结果 |
|---|---|---|
| A–E（R7.0） | 内存/范围/安全/UX/性能 | 13.8GB 根因、Scope/APFS/云占位、非 UTF-8/DB/恢复、默认整个 Mac/i18n、锁克隆/重复遍历等，均进入缺陷账本并修复 |
| F（R7.0） | 验收矩阵/恒真断言/隔离 | 3 处恒真 check、R2.3 仅子集、envelope 缺陷等；后续修复并 84 场景真实重放 |
| G/G2（R7 收口中） | 静态复核 | H/M 级 dupes coverage、refresh lifecycle/CAS/sanitize/增量 totals、mdls/DB 池等，已修复并有测试 |
| Final-A（2026-12-31，只读独立） | 证据/门禁/脚本/文档真实性 | 发现：文档提前宣称 CLOSED（已改 pending）、门禁 Evidence 残留 pending/锁屏文字（已统一）、统一候选结果未留档（已补 `evidence/post-merge-unified-results.json`）、verify 弱（已强化：evidence commit blob/依赖/E2E 分 build/映射/路径/premerge 严格 pending）、helper 完整性（已加传递依赖校验）、sentinel 文档夸大（已改为路径类别聚合说明）、弱断言/末位数字（已修文档并记 L12，E2 截图已入库） |
| Final-B（2026-12-31，只读独立） | 产品安全/边界 | 结论：无 OPEN Critical/High/Required Medium 误删/不可恢复缺陷；发现导航树截断文档与代码不一致（已修正 L4/05/02/21/final-closure：导航树截断只披露、不污染统计/快照；记录上限独立 PARTIAL/不复用）、scope exclusions API 边界、refresh 权限变化校验、小文件增长、mount/设置事务/取消延迟等非阻塞项（已记录 L7–L10）；文件计划/隔离/恢复/DB 故障注入/负控/增量刷新安全性核实成立 |

## 2. 最终只读复核结论（已 PASS）
- Final-A（证据/门禁/脚本/文档）首轮发现 1 High（文档提前 CLOSED）、2 Medium（门禁 stale Evidence/统一候选结果未留档/verify 弱/helper 完整性/sentinel 文档/弱断言）等，全部修复：文档改 pending→合入后更新最终；门禁文字归一；统一结果归档 `post-merge-unified-results.json`；verify 强化（evidence commit blob、传递依赖、E2E 分 build、454 映射、个人路径/用户名扫描、premerge 强制 pending、review 状态一致性）；还原弱断言声明并记 L12；补 E2 截图。二轮发现 unified 结果未脱敏（已修 `$HOME`/`<VOLUME>`/`<LAB>` + verify 用户名正则）并通过 `verify_final_evidence.py --premerge`。
- Final-B（产品安全實）发现 1 需修正文档-代码语义（导航树截断被误写为 partial_reason/拒绝复用），以及非阻塞 Medium/Low（scope exclusions API 边界、refresh 权限校验、小文件增长、mount/根计数、apps identity、设置事务、smart 取消、按钮禁用、partial_reason 掩蔽 special）。文档已按真实语义修正（L4/05/02/21/final-closure/09），非阻塞项记 L7–L13；确认无 OPEN Critical/High/Required Medium 数据误删/不可恢复缺陷。
- 再次只读复核：Final-A 确认无剩余阻断项（`VERIFY_OK (premerge)` at b0d07ac8）；Final-B 确认干净无阻塞文档矛盾（05 修正+L13）。此后仅合入 main、Phase 15 干净构建/工程/冒烟、Phase 16 清理和最终门禁/文档更新；产品源码未再改变（`bfc417f0` 后仅 docs/scripts/verify/r7prod 脚本一行）。

## 3. 最终复核记录
- 复核对象：最终产品 subtree `20e5afb0`（完整 84 场景）/ `bfc417f0`（统一） / main 验证提交 `17edab9b`（tree `842c7681`，仅脚本后续）。
- 最终结果：`INDEPENDENT_REVIEW=PASS`、`FINAL_INDEPENDENT_REVIEW_PASS=PASS`；`OPEN_CRITICAL=0`、`OPEN_HIGH=0`、`OPEN_REQUIRED_MEDIUM=0`；残余非阻塞限制见 `25-known-limitations.md` L1–L13。
- 最终 main 构建/复验/清理证据：`evidence/post-integration-main-results.json`、`final-gates.json`、`24-cleanup-ledger.md`；`verify_final_evidence.py`（严格）`VERIFY_OK (closed)`。
