# R8.0 现状审计（基线 09f7bc3b / 本地 main）

## 1. 审计范围与结论

- 审计对象：`src/pages/cleanup/`、`src/components/cleanup/`、`src/store/cleanup{,_R3,_Disk}.ts`、`src/types/cleanup*`、`src/lib/cleanup*`、`src/lib/i18n/messages/cleanup.ts`、`src-tauri/src/cleanup/`、`crates/muxlayer-cleanup/`、`scripts/cleanup-acceptance/` 及 `docs/cleanup-center/r7/`。
- 结论：R7 的扫描引擎、共享快照、保护策略、计划/执行/隔离/历史安全机制完整可复用；主要问题集中在前端产品形态（技术信息外露、入口重复、配置前置）、开发清理仍要求手动添加开发目录、概览/列表统计口径与异步状态管理不完整，以及 10 个已列缺陷均可在基线代码中定位。

## 2. 扫描能力基线

| 模块 | 基线行为 | R8 处理 |
|---|---|---|
| 磁盘分析 / 大文件 / 重复文件 | R7 已有 `ScanScope`，默认 EntireMac；共享磁盘快照供大文件/重复文件复用 | 保留引擎；前端移除扫描范围选择器与覆盖率技术卡片，统一由设置管理范围；默认整个 Mac |
| 智能清理 | `scan_smart` 扫描 HOME/Library、临时目录、浏览器缓存、安装包、崩溃报告、残留；规则默认全开 | 保留；界面改为空状态→分类列表→固定底部栏 |
| 开发清理 | `manager.start_scan` 在 `dev_roots` 为空时直接报错“请先添加开发目录”；只扫描配置目录 | 后端默认按统一 ScanScope（EntireMac）全盘发现；授权根由发现的项目动态推导（绝不授权 `/`）；扫描剪枝系统/噪声目录 |
| 软件卸载 / 残留 / 启动项 | 平台原生发现与只读检查完整；界面暴露 Bundle ID、路径、签名/Team、plist 等 | 保留后端；默认界面只展示用户可识别信息，技术信息仅按需展开 |
| 隔离区 / 历史 / 设置 | 恢复/清除/历史/保护规则完整；设置含并发、TTL、开发目录、多个技术区块 | 保留后端语义；设置仅保留用户可理解项，自动管理内部参数 |

## 3. 前端问题基线（已确认）

1. 概览：8 个等权卡片、APFS/挂载点/文件系统说明、零数据卡片、重复扫描按钮；刷新按钮只调用 `loadOverview()`，不发起真实扫描。
2. 页面布局不统一：旧页面混合 `max-w-[1320px]`、`px-5`、内联表格与控制栏，底部操作栏仅在部分页面存在。
3. 技术信息直接展示：`CoverageCard`、`ScanScopeSelector`、`Scope` 指纹/快照信息、路径列表、SHA-256、plan id、有效期、Bundle ID、Team ID、plist 路径等。
4. 开发清理首次使用要求添加开发目录；详情偏技术字段。
5. 大文件/重复文件：`applyQuery` 恒将 `offset` 归零（BUG-01）；重复文件选择在翻页时被裁剪（BUG-03）；大文件选中大小 Map 在新扫描时未清理。
6. 异步状态：`cleanupR3` 与 `cleanupDisk` 的加载函数无请求序号，旧响应可覆盖新响应（BUG-05）。
7. 结果恢复：`FilePlanDialog` 轮询失败达到阈值后回到可确认状态，没有“结果未知”终态（BUG-04）；跨模块刷新依赖弹窗 effect（BUG-07）。
8. 概览查询：`overview.rs` 每次通过 `smart_view` 克隆完整智能清理条目列表（BUG-08），且前端每 20s 轮询概览。
9. 页面状态：未扫描/无结果/失败/取消/部分完成在多处混用（BUG-09）；隔离区占用与已释放空间混排（BUG-10 相关文案/统计）。

## 4. 真实界面基线

- 基线构建为 R7 Debug（`com.mengmian.agentgate.cleanup-r7-acceptance`），R8 重构后使用同一套真实 Tauri Desktop 进行逐页截图与交互验收；截图保存在项目外证据目录（见最终报告路径）。
