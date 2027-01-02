# F1-02 轻量应用发现与证据安全边界

## 结论
`refresh_apps_for_scan` 之前仍会在扫描路径调用 `collect_group_claims`（每个用户应用启动一次 `codesign -d --entitlements`），并调用 `app_bundle_evidence` 读取每个应用 `Contents/MacOS|PlugIns|Frameworks` 目录；Apps 页面加载时又同步执行完整富化。本轮已将扫描路径改为真正的零探测轻量发现，并新增按需/可见行富化。

## 代码改动
- `crates/muxlayer-cleanup/src/app.rs`
  - 新增 `ApplicationEvidenceState { Discovered, OwnershipVerified, Running, Shared, Conflicting, Unknown, Stale }`，`AppInfo.evidence_state` 默认 `Discovered`。
  - `evidence_state_for` 规则保守：缺少 bundle id/不完整→Unknown；同 bundle 多副本→Conflicting；运行中→Running；探测后 `signed==Some(true)`→OwnershipVerified，其余（含未签名或探测失败）→Unknown；未探测→Discovered。富化只补充事实，未签名不会被升级为“已验证”。
  - 新增公开 `probe_app_signature`；`parallel_map` 传播当前 `ScanConsumer` 与进程上下文。
- `src-tauri/src/cleanup/apps_api.rs`
  - 轻量刷新不再执行 `collect_group_claims`、不再读取 `app_bundle_evidence`、不再调用 `mdls`；`group_claims` 为空且 `claims_complete=false`（关联扫描按需解析）。
  - 新增 `refresh_apps_light` 与 `enrich_apps(app_ids)`：仅探测请求的应用，复用 `last_used_cache` 指纹校验，命中则不重复 mdls；只在全部非系统应用不再为 Discovered 时标记 `enriched`。
  - 关联扫描改为按需计算 group claims：先探测目标应用；目标无 App Group 或无签名时无需探测其他应用；目标声明了 App Group 时才并行收集全部应用 entitlements；探测 Unknown 时保持 `claims_complete=false`，Group Container 继续标 shared/不可选（保守）。
  - 新增 Tauri 命令 `cleanup_apps_refresh_light`、`cleanup_apps_enrich` 并注册。
- `src-tauri/src/cleanup/smart_api.rs` / `startupj.rs`：启动项扫描改用轻量刷新；Smart 仅需 bundle id / running，不触发 codesign。
- 前端：`AppsPage` 使用 IntersectionObserver 仅对当前可见行（6 个/批、40ms 合并、in-flight 去重）调用 `enrichApps`；点击详情时对 Discovered 应用单条富化；store 合并返回结果，不再在进入页面时同步全量富化。

## 可复验证据
- `cargo test -p muxlayer-cleanup --test app_light_discovery_test`：PASS（轻量发现 0 外部进程、0 process records、全部 Discovered/signed=None）。
- `cargo test -p muxlayer-cleanup --test r3_app_test`：7 passed（含新增 evidence_states_lightweight_enriched_and_conflicting 与既有 incomplete_claim_info_marks_group_shared_conservatively）。
- `cargo test -p muxlayer-cleanup --test r4_smart_rules_test`：7 passed（含新增 `enrichment_state_does_not_change_smart_app_qualification`，轻量与富化 AppInfo 的 app_cache/app_logs 资格一致）。
- 真实释放：开发目录 94 进程（v2 110）、HOME 114（v2 206）、内部盘 115（v2 137）；进程原因明细中没有 `codesign_signature`/`codesign_entitlements`/`mdls_last_used`（扫描路径零应用探针）。

## 剩余边界
- 前端可见行富化没有组件级自动化测试；真实 Desktop 交互因锁屏未执行。
- 关联扫描在目标应用声明 App Group 时仍需要对其余应用并行执行 entitlements 探测（仅详情按需触发，不在扫描/首屏路径）。
- 系统应用不做签名探测（沿用既有语义），状态保持 Discovered。
