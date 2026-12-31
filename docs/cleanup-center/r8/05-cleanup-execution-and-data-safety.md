# R8.4 清理执行契约、数据安全与设置迁移

## 1. 执行链路（复用 R3–R7，不旁路）

- Dev 清理：`cleanup_plan_create` → `PlanDialog` 确认 → `cleanup_plan_execute(token)` → `OpGuard` 全局互斥 → 执行期重新校验保护规则、扫描代际、文件身份 → 直删（仅可验证可再生的构建/依赖产物）→ 历史落库。
- 文件计划（智能/隔离区/大文件/重复/应用/残留）：`*_plan_create` → `FilePlanDialog` 确认 → `cleanup_file_plan_execute(token)` → 隔离/永久删除 → 结果查询 → 历史。
- 概览“清理推荐项”：`cleanupRecommended` 依次创建 Dev 计划 + 智能计划，在同一确认弹窗中分列“直接删除”和“移入隔离区”，顺序调用两个既有执行接口并分别等待真实结果；两套计划各自保留 TTL/token/身份/保护校验，不新增旁路。部分失败/未知分别展示，未知状态禁用再次执行。
- 所有执行均受后端单飞/互斥与代际失效约束；文件计划成功后后端提升 generation，前端刷新并显示过期，不会用旧数据继续清理。

## 2. 空间口径

- `allocatedBytes` 用于预计释放/占用展示；`freedBytes` 仅统计直接删除或永久清除实际释放；`quarantinedBytes` 单独标注“清空隔离区后才会释放空间”。
- 硬链接共享字节不计入推荐释放（后端已有 shared_hardlink_bytes/共享快照去重）；大文件/重复文件不进入“推荐清理”合计，仅标记“需确认”。
- 概览 `recommended_cleanup_bytes = smart.default_bytes + dev.recommended_bytes`：
  - smart 默认项来自规则 `default_selected` 且可选中/未阻止；
  - dev 推荐 = 默认勾选的 Rust 候选 + 默认可清理的 project 资产 + 可清理且无需联网的全局缓存；
  - 两类路径集合按规则互斥（智能仅处理 Library 特定应用缓存/日志/崩溃/安装包/临时/浏览器/残留；开发只处理项目与工具链缓存目录），不把大文件/重复文件计入。
- 隔离区展示占用与待处理数量，不宣称已释放；清除计划完成后再计入 `freedBytes`。

## 3. 安全边界

- 保留既有：符号链接不跟随、硬链接去重、同路径/身份执行前复核、计划过期、确认令牌、全局互斥、保护/排除规则、`.env`/密钥/`.git`/Agent 数据内置保护、隔离区恢复不覆盖、非 UTF-8 路径拒绝。
- 新增：全盘 dev 扫描授权根只来自发现的项目/仓库/工作副本；`path_within_roots("/")` 不再作为执行白名单（只用于工作副本可见性路径判断）；扫描范围 `exclusions` 合并进 dev 扫描规则，并修复大文件/重复文件直扫回退忽略 `ScanScope.exclusions` 的问题。
- 扫描不执行项目脚本/构建/安装命令，不触发 rustup 自动下载（`RUSTUP_AUTO_INSTALL=0` 不影响逻辑，仅验收环境）；不下载云占位文件（沿用 `SF_DATALESS` 跳过）。
- 真实 HOME 验收仅只读扫描；不执行清理、不修改启动项、不卸载应用。

## 4. 设置与迁移

- 新用户：`dev_roots` 为空 → 使用统一 ScanScope（默认 EntireMac）。设置页显示“整个 Mac”，不要求配置开发目录。
- 旧用户：
  - 已有 `dev_roots` 作为显式限制保留，不静默扩大；设置页“自定义开发目录”可移除或一键“改回扫描整个 Mac”。
  - `scan_scope`、排除/保护规则、扫描历史、隔离区数据原样保留；`sanitize_settings` 继续只清理测试机残留路径。
  - 修改 scan_scope 会标记 dev 快照过期（`mark_dev_stale`）并使共享快照失效。
- 外接磁盘：默认关闭；设置开启后写入 `ScanScope{kind:"volumes", volumes:[selectable...]}`（含外接卷），关闭恢复 EntireMac。
- 普通设置界面仅保留：扫描范围/外接磁盘/跳过文件夹；保护最近使用项目天数；优先选择推荐项（前端选择偏好，localStorage）；不清理的应用/文件目录；默认大文件大小/重复文件最小大小；隔离区入口；自定义开发目录。
- 扫描并发、计划有效期等内部参数不再出现在界面，由后端默认值管理（API 保持兼容）。
