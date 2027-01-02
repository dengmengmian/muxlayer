# 增量测试矩阵

- `crates/muxlayer-index/tests/incremental_test.rs`：29 个场景（01 no_change、02 add、03 delete、04 size、05 content same size、06 restored mtime、07 dir move、08 large dir rename、09 cross boundary、10 delete+recreate、11 hardlink、12 bulk、13 interrupted rollback、14 changes during scan、15 loss full recalibration、16 permission、17 remount、18 quarantine restore、19 external restore、20 cursor unproven、21 root file no rewalk、22 parent+child subtree、23 change set boundaries、review cross-parent move、replaced dir/file type swaps、same root basename multi-scope、new scenario_24 single-link rename/move）。
- 业务增量：`cleanup_r9_a3_incremental_test`（项目依赖闭包 12→1 + full 对账）、`smart_rule_cache_test`（规则映射/单规则重跑）、`dupes_fingerprint_cache_test`（5 场景）、`cleanup_r9_a12_incremental_test`（4）、`cleanup_r9_unified_test`（7）、`cleanup_r9_a3_soak_test`（100 轮增量 + 最终对象 dump parity）。
- I01～I60 映射：既有 29 场景 + 业务测试覆盖 I01–I50 多数核心类别；未逐条独立命名全部 60 项及 I51–I60 全部故障组合，故 AF-017=PARTIAL；不伪造 60/60。
