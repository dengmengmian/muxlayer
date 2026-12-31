# R8.3 全磁盘扫描、扫描生命周期与状态管理

## 1. 默认全盘扫描（后端）

- 统一范围来源：`cleanup_settings.scan_scope`（默认 `ScanScopeKind::EntireMac`）。`resolve_scope` 解析为启动卷根 `/`，跳过系统/虚拟/网络/Time Machine 卷；外接磁盘仅在设置中主动开启后以 `Volumes` 范围加入。
- 开发扫描（`manager.rs::dev_scan_plan`）：
  - `dev_roots` 为空（新用户默认）→ 使用统一 ScanScope 解析出的根，默认 `/`；`discover_authorized_roots=true`。
  - `dev_roots` 非空（旧用户显式配置）→ 保持为显式限制，不被静默扩大；设置页可一键“改回扫描整个 Mac”清除。
  - 扫描规则合并 `resolved.exclusions`（用户排除）为 `exclude` 规则，修复 R7 L7 中 scope 排除未进入直扫策略的不一致。
- 全盘发现剪枝（`scan.rs`）：扫描根为 `/` 时只下钻 `/Users`；跳过 `/System`、`/Library`、`/Applications`、`/usr`、`/private`、`/Volumes`、`/opt` 等系统树；HOME 下跳过 `Library`、`.Trash`、`.cache`、`.npm`、`.pnpm-store`、`.cargo`、`.rustup`、`.gradle`、媒体目录等噪声；保留项目目录与 `.git` 探测。
- 执行授权：全盘扫描的 `authorized_roots` 由发现的项目目录 + 仓库目录 + 工作副本路径动态推导，**绝不以 `/` 或父目录作为清理授权白名单**（`r8_full_disk_dev_test.rs` 覆盖）。计划创建/执行使用快照保存的授权根（`snapshot.authorized_roots`），持久化快照的失效键由 `dev_roots` 或 scope fingerprint 生成。
- 共享快照：概览/磁盘分析发起全盘磁盘扫描后，大文件/重复文件派生自同一 `SharedScanSnapshot`，验证复用计数与不重复枚举；智能清理沿用 HOME 规则扫描；开发扫描独立引擎但范围一致。直接回退路径同样应用 scope 排除规则。

## 2. 统一扫描协调（前端）

- `src/store/cleanupScan.ts` 提供模块级协调器（不绑定页面生命周期）：依次执行 磁盘 → 大文件 → 重复文件 → 开发项目 → 智能清理，每阶段调用现有后端 JobSlot（单飞、可取消、代际隔离），完成后刷新各模块 store 与概览。
- 取消：`cancelFullScan` 取消当前阶段对应后端任务，协调器等待终态后转入 `cancelled`，不显示成功。
- 失败：任一阶段失败/超时进入 `failed` 并保留错误码/消息；不伪造完成。
- 阶段进度仅展示真实阶段与已发现数量，不伪造百分比/剩余时间。

## 3. 状态管理（R8.3）

- 状态归属：
  - 扫描/视图真实状态：后端 JobSlot + 缓存；前端 store 仅镜像。
  - 选择：`cleanup.ts`（开发候选）、`cleanupR3.ts`（智能/残留/隔离区）、`cleanupDisk.ts`（大文件/重复文件），按 scan identity 重置。
  - 清理计划/执行/结果：`cleanupR3.ts`（FilePlan）、`cleanup.ts`（Dev Plan）、`cleanupRecommended.ts`（概览推荐组合，复用两侧计划与令牌）。
- 请求归属：`cleanupR3.ts` / `cleanupDisk.ts` 所有主要读取增加单调序号，过期响应被丢弃（A→B→B→A 保持 B）。
- 文件计划结果未知：`filePlanUnknown` 终态，禁止再次确认；提供“重新获取结果 / 查看清理历史 / 重新扫描”。跨模块刷新从弹窗 effect 移至 store 成功分支（弹窗卸载/路由切换仍会刷新）。
- 选择规则：
  - 大文件/重复文件跨页保留选择与大小；新扫描/清理后重置；隐藏选择数量在底部栏显示；重复文件每组保留路径持久化，跨页构建计划。
  - 开发项目/智能清理选择跨搜索与分页保留，扫描切换重置。
- 概览查询性能：新增 `smart_api::smart_summary` 轻量摘要（不克隆完整 SmartItem 列表），概览不再定时轮询。
