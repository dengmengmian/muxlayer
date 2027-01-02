# Smart 规则级增量

- `SmartScanCache` 保存 `rule_cache`/running/installed signature/day_bucket；`scan_smart_with_source_reuse` 按 `SMART_RULE_IDS` 复用未受影响规则；`smart_rules_for_path` 做路径依赖映射。
- 测试：`path_dependency_mapping_is_rule_specific`（含嵌套 temp、leftovers 目录回归）、`single_cache_change_reexecutes_only_the_related_rule`（Homebrew 变化仅重跑 `smart.cache_generic.v1`，其余复用）；`rules_evaluated/rules_reused` 记录在 SmartScan。
- 限制：day bucket 跨日才失效日志/崩溃/临时规则；未对任意时间阈值穿越做连续时钟依赖；全局候选 Smart 文件无 nlink 信息，以 `sharing_unknown=true` 保守处理。
