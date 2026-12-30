# 独立审计与复核

## 1. 历史独立审计（R7 实施与收口）
| 审计 | 范围 | 关键发现/结果 |
|---|---|---|
| A–E（R7.0） | 内存/范围/安全/UX/性能 | 13.8GB 根因、Scope/APFS/云占位、非 UTF-8/DB/恢复、默认整个 Mac/i18n、锁克隆/重复遍历等，均进入缺陷账本并修复 |
| F（R7.0） | 验收矩阵/恒真断言/隔离 | 3 处恒真 check、R2.3 仅子集、envelope 缺陷等；后续修复并 84 场景真实重放 |
| G/G2（R7 收口中） | 静态复核 | H/M 级 dupes coverage、refresh lifecycle/CAS/sanitize/增量 totals、mdls/DB 池等，已修复并有测试 |
| Final-A（2026-12-31，只读独立） | 证据/门禁/脚本/文档真实性 | 发现：文档提前宣称 CLOSED（已改 pending）、门禁 Evidence 残留 pending/锁屏文字（已统一）、统一候选结果未留档（已补 `evidence/post-merge-unified-results.json`）、verify 弱（已强化：evidence commit blob/依赖/E2E 分 build/映射/路径/premerge 严格 pending）、helper 完整性（已加传递依赖校验）、sentinel 文档夸大（已改为路径类别聚合说明）、弱断言/末位数字（已修文档并记 L12，E2 截图已入库） |
| Final-B（2026-12-31，只读独立） | 产品安全/边界 | 结论：无 OPEN Critical/High/Required Medium 误删/不可恢复缺陷；发现导航树截断文档与代码不一致（已修正 L4/05/02/21/final-closure：导航树截断只披露、不污染统计/快照；记录上限独立 PARTIAL/不复用）、scope exclusions API 边界、refresh 权限变化校验、小文件增长、mount/设置事务/取消延迟等非阻塞项（已记录 L7–L10）；文件计划/隔离/恢复/DB 故障注入/负控/增量刷新安全性核实成立 |

## 2. 最终只读复核结论（预合入阶段）
- Final-A 提出的 High/Medium 文档/证据问题已修复；Final-B 未发现产品 Critical/High/Required Medium；其非阻塞发现已如实披露到 `25-known-limitations.md`，无隐藏或降级绕过。
- 最终独立复核（再次只读复核修复后的证据/门禁/文档 + 合入后 main 复验）结果与任何额外修复记录将在本文件 §3 追加；`FINAL_INDEPENDENT_REVIEW_PASS` 在复核通过后置 PASS。

## 3. 最终复核记录
PENDING — 待修复提交后再次只读复核，并在合入/复验/清理后确认最终 main 身份。
