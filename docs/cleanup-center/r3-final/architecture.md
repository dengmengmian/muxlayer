# Cleanup Center R3–Final 架构摘要

- Core `crates/muxlayer-cleanup`（`unsafe_code=forbid`）：`fileops`（fd 相对隔离/恢复/purge/身份校验）、`app`（发现/关联证据/残留/group claims/官方卸载器）、`rules`（13 规则与浏览器缓存白名单/最小年龄/取消）、`disk`（树/分类/硬链接/包/刷新）、`large`、`dupes`（尺寸→指纹→SHA-256→逐字节+O_NOFOLLOW fd 校验）、`startup`（只读 plist/launchctl 解析）、`fsmeta`/`plist_min`/`util`。
- Desktop `src-tauri/src/cleanup`：`shared`（generation 失效/单飞 JobSlot/取消）、`fileplans`（统一计划、两阶段 journal、执行前重校验、保留副本、恢复冲突、purge/purging、reconcile、有界结果、隔离区分页）、模块适配器 `apps_api/smart_api/diskj/largej/dupesj/startupj/overview`、SQLite 增量迁移。
- Frontend：Zustand `cleanupR3`/`cleanupDisk`，页面 Overview/SmartCleanup/Apps/Leftovers/Startup/DiskAnalysis/LargeFiles/Duplicates/Quarantine/History/Settings，组件 `Treemap`/`FilePlanDialog`，i18n zh/en。
- 前后端边界：前端只提交后端生成的计划/条目 ID；路径、保护、身份、运行状态、保留副本复核均在可信后端。
