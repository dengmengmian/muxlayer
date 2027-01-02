# 崩溃与损坏恢复

- 1M/5M staged crash matrix（`evidence/crash-recovery-matrix.json`）：每一阶段独立复制基线 DB，子进程写入目标比例后 exit 99，不提交 finish；重开验证旧 generation 完整可查询。
  - 1M：write_1/25/50/90/staging_complete 全部 `previous_files_preserved=true`；open 0.44–34.68ms，首摘要 0.17–0.82ms，完整校验 0.53–2.03ms。
  - 5M：全部 5 阶段保留；open 2.04–39.27ms，首摘要 0.21–0.75ms，完整校验 0.66–2.13ms。
- 权威恢复：staging scope_id 在 publish 前不可见；rollback/drop 保旧代；损坏恢复测试覆盖 corrupt DB 隔离/重建/业务表隔离；`index_test` 含取消/回滚/迁移/heal deferred indexes。
- 限制：staging 旧行回收未单独计时（GENERATION_RECLAMATION=PARTIAL）；真实 5M 以外超大库未测。
