# 26 后续实施路线（R9.1–R9 Final）

原则：先修数据真相源与平台基础，再扩规则/卸载/重复；每阶段独立可交付、可回滚、可验证；不提前实现未来功能。以下为建议顺序，取决于 R9 审计结论。

## R9.1 扫描引擎基础（最高优先）

- **目标**：一次枚举 + 原生批量 + 有界并行 + 正确会计口径；修复 R9-001/003/005/006/008/009/011。
- **范围**：新增 `platform/{macos,windows}` 枚举 trait；macOS `getattrlistbulk`（含 cloud 禁实体化、ENOTSUP 回退、clone 属性可选）；Windows 修复编译 + `GetFileInformationByHandleEx(FileIdBothDirectoryInfo)`/`FindFirstFileExW` 回退；统一 Accounting 结构（logical/allocated/shared/confidence）；修复 Cargo 1.98 split build-dir 锁识别；Skeleton 流式 emit；范围分层（系统/用户/只读参考）。
- **非目标**：持久索引、完整规则、卸载器、Windows 执行链。
- **影响模块/文件**：`platform.rs`、`fsmeta.rs`、`disk.rs`（拆枚举/派生）、`scan.rs`（去掉 sizing 重复走盘，先兼容）、`rustmod.rs`（锁文件适配）、`fs_safety_unix.rs`、`scan_with_observer`、`src-tauri` streaming；新增 `platform/macos.rs`/`windows.rs`。
- **数据迁移**：无（先不改 SQLite 表）；对外 JSON 字段保留兼容，新增 `accountingConfidence/scopeLayer` 默认值。
- **平台差异**：macOS clone/APFS/POSIX 权限；Windows FileId/AllocationSize/Reparse/无权限；缺失能力返回 unsupported/estimated。
- **风险**：行为变化导致现有候选数量/统计变化；Windows 新 API 运行时差异（需真机）；并行控制在低端机 IO 饱和。
- **测试矩阵**：PoC 语义对账（夹具/HOME/`~/Develop/app`）；`scan_rust_test`（含 split build-dir）、`cargo_lock_test`、`r5_disk_test`、`r8_full_disk_dev_test`；Windows `cargo check` + acceptance.ps1（BLOCKED 环境标注）。
- **性能门禁**：HOME 磁盘扫描 ≤30 s；`/` 用户范围扫描跳过系统卷；首批结果 ≤3 s（dev/disk）；每文件 metadata lookup ≤1（可计数断言）；峰值 RSS ≤150 MB/百万文件；`cargo test` 环境固定后全绿（除标注外部）。
- **安全门禁**：不跟随 symlink/reparse；不触发云下载；不把逻辑大小当分配；保护策略在枚举后仍生效；隔离执行链不变。
- **完成条件**：真实 HOME/仓库基准对比记录；Windows 编译修复且无伪数据；所有回归/夹具通过；文档更新。
- **依赖**：无。可并行：macOS 枚举 PoC 集成 / Windows 枚举编译实现 / 会计结构重构。
- **Coding Agent 执行说明**：先写夹具/基准失败测试（对账 + split build-dir + first-result timing），再改平台层；禁止顺手重写规则/UI；提交仅代码+测试+审计证据，不改生产行为以外的输出契约。

## R9.2 持久化索引与增量刷新

- **目标**：SQLite 文件/目录/聚合/代际/游标表；一次扫描写索引；large/dupes/smart 派生；macOS FSEvents + Windows USN（可选/兼容）；重启可复用（只读/校验后刷新）；修复 R9-007/012/023/026。
- **范围**：`snapshot.rs` 演进或新 `index/` 模块；`store.rs` migration；`diskj/largej/dupesj/smart_api` 查询接口；FSEvents（macOS）与 USN（Windows 增强）；变化回退全量；摘要/分页 IPC。
- **非目标**：新增数据库服务/KV；远程同步；常驻 daemon（按需/低优先级监听即可）。
- **影响模块/文件**：`crates/muxlayer-cleanup/src/{snapshot.rs,disk.rs,large.rs,dupes.rs,scope.rs}`、新 `index.rs`/`changes/`、`src-tauri/src/cleanup/{store.rs,manager.rs,diskj.rs,largej.rs,dupesj.rs,smart_api.rs}`、`src/store/cleanup*.ts`。
- **数据迁移**：M1-M4（见 23）；保留旧展示快照兼容期；索引重建/清空入口。
- **平台差异**：FSEvents per-disk eventId/drop flags；USN 管理员/NTFS/Journal 失效；非 NTFS 兼容重扫。
- **风险**：索引数据陈旧误判（必须执行前实时校验）；SQLite 写入成为瓶颈（benchmark 先行）；事件丢失/重挂载处理复杂。
- **测试矩阵**：10 号文档 20 个增量场景（每个与独立完整扫描对账）；崩溃中断/事务；1M/5M 合成写入 benchmark；桌面切换/重启恢复。
- **性能门禁**：打开索引 ≤300–500 ms；无变化检查 ≤3 s；常规增量 ≤5 s；索引写入 ≤扫描 wall 15%；无变化重扫不重复枚举未变目录（计数器断言）；每百万文件索引大小/内存有实测报告。
- **安全门禁**：索引不绕过保护；敏感路径不返回内容；清理/恢复后 generation 递增并使旧计划失效；崩溃不会半提交；外部卷失效不误删。
- **完成条件**：真实 HOME 首次/二次/增量基准 + 20 场景夹具 + 迁移/回滚演练通过。
- **依赖**：R9.1。可并行：SQLite schema/写入器 benchmark / macOS FSEvents / Windows USN 调研实现。
- **Coding Agent 执行说明**：先 benchmark SQLite 写入与查询，拿到数据再定字段/批量大小；先让 disk+large+dupes 单链走通，再接 dev/smart；每个事件丢失路径写失败测试；不要顺便改规则内容。

## R9.3 空间计量

- **目标**：APFS clone/共享、稀疏、压缩、硬链接统一去重；隔离 purge 释放置信度；观测实际释放（df/statfs 前后差）；修复 R9-010/013/024/025。
- **范围**：Accounting 结构（allocated/logical/shared/reclaimable/freed_observed/confidence）、clone 属性读取与索引持久化、purge 预检 clone 引用、quarantine 记录 shared/estimated、`large.size_bytes` 语义修正、UI 口径。
- **非目标**：系统快照/Purgeable 清理（只展示）；Windows 完整 NTFS 压缩/ADS 清理（只计量/保护）。
- **影响模块/文件**：`accounting.rs`、`tree/tree_unix.rs`、`fileops/`、`disk.rs`、`dupes.rs`、`large.rs`、`index` 会计字段、前端展示。
- **数据迁移**：索引加 shared/clone/confidence 列；quarantine/history 加 observed delta/confidence 字段（可为空）。
- **平台差异**：macOS APFS clone id；Windows AllocationSize/压缩/稀疏（R9.1 先具备基础）；不支持返回 estimated/unsupported。
- **风险**：clone 检测依赖 FS/属性（网络卷/非 APFS 不可用）；实际释放受并发写入影响；UI 文案/统计变化。
- **测试矩阵**：夹具（硬链接/稀疏/clone/symlink/目录）+ 隔离 purge/restore 前后 df + `du`/`df`/原生 PoC 对账；Windows 真机（BLOCKED）。
- **性能门禁**：clone 属性获取不增加额外每文件 syscall（并入已有枚举）；索引写入增量可控。
- **安全门禁**：不把 selected 估算当已释放；高估/不确定必须显式；删除仍受身份/保护复核。
- **完成条件**：隔离空间实验自动化且与实际 df 对账；当前 HOME/仓库误差有记录；UI 一致展示口径。
- **依赖**：R9.1/R9.2。可并行：clone 检测 PoC / purge 预检 / UI 指标。

## R9.4 清理规则体系

- **目标**：声明式规则引擎 + 补齐高价值类别（Node/Python/Go/Java/Android/Apple/容器/AI/国内软件/Windows 开发），每条带 L0-L4/保护/夹具；修复 R9-011/015/020/021/022。
- **范围**：`rules/` 规则集与 validator；`ecosystem.rs` 重构为规则/validator；业务归属共享；开发资产从索引派生；修复 Node tracked、Swift 阻塞、Python walk；smart 规则声明化。
- **非目标**：不引入任意脚本执行/远程未签名规则；不做无关 UI 重构。
- **影响模块/文件**：`rules.rs`、`ecosystem.rs`、`rustmod.rs`、`app.rs`（归属共享）、新 `rules/` schema+加载器、前端规则 i18n/状态映射。
- **数据迁移**：规则集版本化；`cleanup_scan_snapshots` rule_set_version 失效；不破坏现有 RuleDef 字段。
- **平台差异**：macOS/Windows 路径变量、保护清单、应用/缓存位置；共享组件/国内厂商目录需证据模型。
- **风险**：规则放宽引入误删；必须逐条正/反夹具+默认策略保守+隔离恢复；规则数量大需优先级裁剪。
- **测试矩阵**：每条规则正例/拒绝例/共享保护/运行中/权限/变更；真实 HOME 只读规则命中清单；隔离清理重建。
- **性能门禁**：规则匹配 O(文件数) 流式，不增加全量额外 walk；HOME dev 扫描保持 R9.1/R9.2 目标。
- **安全门禁**：L3/L4 硬阻断；公共保护不可绕过；所有新增可清理项先满足证据标准（禁止目录名白名单）。
- **完成条件**：覆盖矩阵更新的实现状态/默认策略/夹具全部可复验；高风险类别先只读/手动；未实现项在 UI 明确“未支持”。
- **依赖**：R9.1-R9.3。可并行：按生态切片（Node/Python/Java/Apple/容器/AI/国内软件/Windows）。

## R9.5 清理执行与数据安全

- **目标**：Windows 安全执行链/隔离/恢复；tracked/手工修改保护；错误/中断/竞态全夹具；修复 R9-002/014/022/024/027。
- **范围**：Windows handle-based 操作、同卷隔离/回收站、reparse 防逃逸；git tracked/手工修改检测；执行器统一 confidence/freed；权限失败与恢复状态机；安全测试夹具。
- **非目标**：内核驱动/提权绕过/系统服务修改。
- **影响模块/文件**：`fs_safety/windows*`、`fileops/windows*`、`tree/windows*`、`plan.rs`、`execute.rs`、`protection.rs`、`ecosystem.rs`（tracked 检测）、测试。
- **数据迁移**：quarantine 条目加 platform/confidence/observed 字段。
- **平台差异**：Windows reparse/junction/ACL/文件锁/长路径；macOS fd 链已成熟。
- **风险**：Windows 文件被占用/权限/防病毒拦截；执行中断恢复；SYSTEM 保护。
- **测试矩阵**：16 号文档全部误判场景（symlink/reparse/junction/文件替换/目录变符号链接/硬链接仍被引用/共享缓存/应用运行/扫描后保护变化/中途退出/恢复冲突/Windows 锁/云占位）+ 隔离恢复 E2E。
- **性能门禁**：执行前复核不重复全树多次（按候选身份+必要摘要）；大目录删除/隔离可取消。
- **安全门禁**：任何不确定 → 阻断/保持；不覆盖恢复；不跟随链接；不自动重试危险操作；日志脱敏。
- **完成条件**：macOS 全绿 + Windows 真机验收（R9.6/28 前置）通过；故障注入覆盖崩溃/中断。
- **依赖**：R9.1（平台）、R9.3。可并行：macOS tracked 检测 / Windows 执行链。

## R9.6 软件卸载

- **目标**：macOS 归属/官方卸载器/残留状态细分；Windows Registry/MSI/AppX/Services/Tasks 清单与官方卸载；共享组件保护；修复 R9-018/019。
- **范围**：`app.rs` 扩展 + 新 `ownership` 模块；Windows `app_inventory`；官方卸载器白名单执行 + 卸载前后快照；残留置信度；注册表只读/受控清理；隔离恢复。
- **非目标**：不自动批量静默卸载；不绕过系统权限；不清理不可确认共享组件。
- **影响模块/文件**：`app.rs`、`apps_api.rs`、`startup.rs`、新 Windows inventory/registry/msi 模块、`protection.rs`、`plan/execute`、UI 归属展示。
- **数据迁移**：新增应用清单/归属证据表或缓存；history 记录前后差异；不删旧数据。
- **平台差异**：macOS Bundle/receipt/cask/entitlements/Launchd；Windows Registry 32/64/MSI/AppX/UninstallString/MsiExec。
- **风险**：误认共享文件（厂商共享组件）；执行第三方卸载器参数注入/弹窗/残留；权限提升体验；应用在外部卷误判。
- **测试矩阵**：隔离测试应用（macOS/Windows 各自打包）安装-归属-卸载-残留-恢复；共享组件夹具；多用户/外置卷状态；参数注入安全测试。
- **性能门禁**：应用发现并行（HOME 78 应用 3.47 s 当前；目标 <2 s 可接受）；只读扫描不阻塞 UI。
- **安全门禁**：官方卸载器必须用户确认+路径/签名校验+参数白名单；不执行未知命令行；共享/用户数据禁止；删除走隔离。
- **完成条件**：真实 HOME 只读归属预览记录；隔离应用 E2E 通过；Windows 真机 BLOCKED 则明确未通过。
- **依赖**：R9.1/R9.4/R9.5。可并行：macOS 归属增强 / Windows 应用清单。

## R9.7 重复文件与深度分析

- **目标**：修复硬链接漏报、clone 估算、并行哈希、持久缓存、执行验证；修复 R9-016/017。
- **范围**：`dupes.rs` 分组/缓存/并行/验证；与索引集成；缓存失效（含 ctime/ino）；保留副本 E2E；clone 共享；大文件分类改进。
- **非目标**：音视频相似/图片相似（不在需求核心）；跨设备重复。
- **影响模块/文件**：`dupes.rs`、`index` 缓存表、`plan/execute` 文件计划、测试。
- **数据迁移**：新增 content cache 表（带版本/算法）；可清空。
- **平台差异**：硬链接 inode vs FileId；clone APFS；缓存路径/权限。
- **风险**：缓存陈旧误报（必须内容验证兜底）；并行 IO 争用；大文件内存。
- **测试矩阵**：19 号文档全部场景 + 保留副本消失/文件变化/读失败 + 真实开发目录性能 + 隔离删除/恢复。
- **性能门禁**：真实 `~/Develop/app` 重复扫描从 6.03 s 降到 ≤3 s（接入索引后），哈希吞吐提升且内存有界；缓存命中/失效有计数器。
- **安全门禁**：不基于名称/大小/抽样执行删除；每组保留至少一份并执行前验证；不确定不删。
- **完成条件**：夹具全过 + 生产目录基准记录 + 缓存失效测试。
- **依赖**：R9.1/R9.2/R9.3。可并行：缓存/并行/硬链接修复。

## R9 Final

- 目标：双平台完整集成、真实 Desktop 验收、真实文件系统验收、Windows 真机验收、性能/安全门禁全过并回写文档。
- 范围：全部模块集成、发布构建、迁移、UI 文案口径、回滚演练、资源清理。
- 完成条件：27 号验收契约全部 PASS（或明确 BLOCKED 且不允许发布声称为已支持）；Windows 真机通过；无未解决高严重度 issue；文档同步。
- 依赖：R9.1–R9.7；Windows 真机环境。
