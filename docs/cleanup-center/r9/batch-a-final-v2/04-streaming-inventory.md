# A3.1 流式 Inventory 与临时预览

- 实现：`crates/muxlayer-index/src/preview.rs`（有界 top dirs/files/projects/cache 类别，state="provisional"）；`FullScanWriter::ingest_batch` observer；`build_full_index_with_coverage_observer` / `sync_scope_with_observer`；`src-tauri/src/cleanup/unified.rs` 150ms 节流回调 + 本地 `preview_timing`（避免 sync 覆盖 metrics）+ 完成清除；前端 `ProvisionalPreview.tsx`/`cleanupScan.ts`/Overview/DiskAnalysis pages/i18n。
- 真实结果：受控/真实扫描 `first_result_ms` 2.635–2.871s（首批真实枚举条目，含 apps 预热）；`first_provisional_ms` 在 streaming 测试覆盖且 ≤ first_result；`provisional_updates > 0`；完成状态 `provisional == None`。
- 安全边界：provisional 仅进入运行态 `UnifiedStatus` 展示；不生成 Candidate、不进入 fileplans/计划/隔离/删除；计划创建仍依赖已验证模块/共享快照 generation 协议。前端测试覆盖 provisional store 清理与不可操作展示。
- 已知限制：真实 Desktop 渲染首帧因锁屏无法取证（BLOCKED）；任务优先级调度未引入独立调度器（PARTIAL）。
