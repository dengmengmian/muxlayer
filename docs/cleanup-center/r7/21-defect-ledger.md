# R7 缺陷账本（最终状态）

说明：状态区分“修复并自动化验证”与“修复后最终 GUI 未重验（锁屏阻塞）”。OPEN_HIGH/CRITICAL 指已确认未修复缺陷；修复但最终候选 GUI 未复验的风险已在 final-gates 标 PARTIAL/BLOCKED。

| ID | 级别 | 问题 | 根因/源码位置 | 修复 | 测试/证据 | 最终状态 |
|---|---|---|---|---|---|---|
| MEM-01 | High | 应用页 13.8/13.3GB 峰值、1–4GB 稳态 | `platform.rs::app_icon_data_url` 全尺寸 1024² 解码、无 autoreleasepool、~78 并发 IPC、IconServices 缓存、前端无界缓存 | 88pt CGImage+autoreleasepool+PNG+256 串行缓存；前端 LRU 256 不缓存失败 | R7-MEM-01-DEBUG 13/13（峰值 210.2 MiB）；最终 GUI 未复测 | 已修复（pre-final 实测） |
| PERF-APP-01 | High | 应用刷新 8.3s | 全量 path_size/codesign/mdls | path/probe 缓存、workers 6、mdls 5s TTL | pre-final 缓存刷新中位 514.5ms；最终未复测 | 已修复（pre-final 实测） |
| SCOPE-01 | High | 无 ScanScope；large/dupes 拒绝 `/`；默认 Home | 旧架构 | `scope.rs` 统一 scope + 后端 `scope_api.rs`，默认 EntireMac | R7-SCOPE 33/33；core 测试 | 已修复（pre-final 实测） |
| SCOPE-02 | High | APFS 同 st_dev 卷组/挂载边界不可靠 | 旧 dev+pseudo 判断 | 挂载表 TTL 缓存 + 根 dev + visited (dev,ino) + pseudo/system leaf | core 测试；真实全盘 1/14 卷、无跨卷重复 | 已修复 |
| SCOPE-03 | High | 云占位未识别，dupes 可能读取触发下载 | 无 SF_DATALESS 检测 | `fsmeta.is_dataless`；扫描计数不读；dupes/large 跳过保护 | core 云占位测试；真实全盘 53,372 未读取 | 已修复 |
| SCOPE-04 | High | dupes root 禁用检查先于 canonicalize，symlink 根绕过 | `dupes.rs::validate_root` | 先 canonicalize 再校验；scope 拒绝 symlink 根 | core 测试 | 已修复 |
| SCOPE-05 | Medium | 250k 节点截断真实 `/`；卷信息口径/覆盖报告缺失 | `disk.rs::MAX_NODES` 250k；无 coverage | 1,000,000 节点；包内部聚合；coverage/权限分类/未归属 | 真实全盘完整遍历 851k 目录 4.3M 文件；不再 truncated | 已修复（pre-final 实测） |
| SCOPE-06 | Medium | 排除/硬链接/重叠根/特殊路径缺失 | 旧扫描器 | 排除剪枝+canonicalize+policy 优先配额；硬链接 inode 去重；父子根去重；非 UTF-8 跳过计数 | core/scope 测试；真实全盘 hardlinks 53 | 已修复 |
| SAFE-01 | Critical | 非 UTF-8 lossy 后可能误命中/误删 | 旧 `to_string_lossy` 路径识别 | 扫描跳过非 UTF-8（含目录计数）；计划/移动/恢复拒绝 U+FFFD/NUL/非 UTF-8 | core/Tauri 测试 | 已修复 |
| SAFE-02 | High | 关键 DB 写失败被 `let _ =` 吞掉 | `fileplans.rs` | 错误捕获汇总+传播；DB 池失败也记录；quarantine/purge/history 写失败明确状态/错误 | `cleanup_r7_test`；clippy；最终自动化通过 | 已修复（自动化验证） |
| SAFE-03 | High | purge 失败卡 purging；reconcile 一律 recovery_required | `fileplans.rs` | purge Err 状态恢复；reconcile 状态矩阵；`?` 传播 | `cleanup_r7_test` reconcile 矩阵 | 已修复（自动化验证） |
| SAFE-04 | High | restore 无 restoring 两阶段，崩溃不可恢复 | `fileplans.rs`/`fileops_unix.rs` | 两阶段 restoring → restored/recovery_required；不覆盖目标 | 状态机测试；R7-SCOPE 隔离→恢复真实 | 已修复 |
| SAFE-05 | High | 保护规则读失败回退空策略 | `shared.rs::policy_now` | 计划创建/执行 `try_policy_now` 失败中止 | `cleanup_r7_test` 缺失 schema 中止 | 已修复 |
| SAFE-06 | Medium | quarantine rename 后状态错乱；lossy lexical_under；keep 重复重哈希 | `fileops_unix.rs`/`fileplans.rs` | recovery_required；精确 OsStr 组件；组级完整校验+移动前廉价身份复核 | core/Tauri 测试；R7-SCOPE 3 副本移 1 留 2 | 已修复 |
| PERF-03 | High | 缺最终逐字节确认；keep 每次重哈希 | `dupes.rs`/`fileplans.rs` | 1MiB 逐字节 compare+身份前后复核；执行前组级复核 keep | core 逐字节变异字节负控；R7-SCOPE | 已修复 |
| PERF-01 | High | 全局锁跨 I/O、查询 clone 整树、mount 高频 spawn | `diskj.rs`/`disk.rs` | Arc 结果+分页；锁外扫描；新扫描释放旧树；refresh 取出 Arc 传排除；mount/overview 缓存 | 自动测试；审计 G 复核；最终 GUI 未复测 | 已修复（最终 GUI 未复测） |
| PERF-02 | High | 三模块重复遍历/无复用 | 旧扫描器 | 共享快照 + large/dupes 快照派生；复用计数 | core 0 枚举测试；R7-SCOPE；真实全盘 large 1.168s/dupes 复用 | 已修复（快照下限 256KiB 已披露） |
| PERF-04 | Medium | 取消/旧结果 fence、轮询固定等待等 | `shared.rs` JobSlot/脚本 | JobSlot 取消/代际；脚本移除固定等待/假通过 | 自动化/脚本审查；最终 GUI 未跑取消 | 部分验证 |
| UX-01 | High | 无统一 Scope 选择器；路径杂乱 | 旧页面 | ScanScopeSelector+CoverageCard；默认整个 Mac；阈值 100MB/预设 | R7-SCOPE 33/33；截图；最终 GUI 未复测 | 已修复（pre-final 实测） |
| UX-02 | High | 动态英文/中文残留、raw error 直显、警告 token | cleanupFormat/i18n/UI | 新增映射+警告/warn 键+planError 详情+FilePlanDialog 标题；i18n 测试 | vitest 1104；最终 GUI 未做英文矩阵 | 已修复（自动化验证） |
| UX-03 | High | 实验路径污染真实配置 | settings/protections/dev_roots | 生产构建清洗 JSON scope/dev_roots/app_extra_dirs/rules；测试构建保留 | `cleanup_r7_test` 真实 JSON；sentinel | 已修复 |
| UX-04 | Medium | 警告堆叠、阈值重复、可访问性、失败态 | 旧 UI | 简化顶部、单选阈值、aria/prop、failed tag、警告本地化 | vitest/tsc/eslint；最终视觉未全验 | 部分验证 |
| ACC-01 | High | 3 处恒真断言+死分支/空断言 | s_r5_disk/s_real_readonly/s_sfltool | 真实断言替换；Scenario count>0 防 0 PASS；run 脚本严格 | 审计 G 复核；R7 脚本收紧 | 已修复（历史全套未跑） |
| ACC-02 | High | R2.3 36 场景未完整重放 | s_r23.py | 工具迁移 tracked；未完成全 36 重放 | 文档清单 | 未完成（PARTIAL） |
| ACC-03 | High | Release R6-02 焦点抢占超时 | s_r6.py | 目标 PID/前台轮询、restore_muxlayer_focus、只退出测试启动 Settings、诊断 | 静态审计；未真实重跑 | 修复未验证（BLOCKED） |
| ACC-04 | High | 测试隔离仅改数据目录，WebKit 写生产路径 | build/脚本 | 独立 bundle id + 编译期 ID；全量 sentinel；测试产物清理 | R7-SCOPE/MEM/REAL sentinel 0 变化；真实 WebKit 测试 ID 产物 | 已修复（pre-final 实测） |
| ACC-05 | High | 验收工具在 gitignored 路径、r3ui 无源码、无 envelope/`|| true` | docs/dev | 迁入 tracked scripts/cleanup-acceptance + Swift 源 + envelope 字段 + 严格 run 脚本 | git tracked 39 files | 已修复 |
| AUDIT-G-01 | High | 快照派生 dupes 用空错误覆盖 partial/complete/totals 假“完整扫描”；totals 被重复组字节覆盖 | `dupes.rs::analyze_duplicates` | 派生保留快照 partial/complete/权限/跳过/totals；仅 terminal（取消/截断/失败）覆盖 | 新增 core 回归测试 | 已修复 |
| AUDIT-G-02 | Medium | refresh clone 整树/丢排除；增量 meta 不更新/不 stale；sanitize JSON 检测恒假；排除大小写/别名不一致；警告 token；planError 吞详情；failed 头显完成；mdls 缓存 None/陈旧；DB 池错误漏记；hidden 不一致；非 UTF-8 目录计数 | 对应源码 | 均已修复（见 `git show 30c06bf` 与 10/12 文档） | 自动化测试最终通过；最终 GUI 未复测 | 已修复（自动化验证） |
| AUDIT-G2-01 | Medium | refresh take 空窗/并发扫描覆盖/version 恒 1/CAS 不足；sanitize 静默移除用户目录丢失 fallback/warning；incremental meta 重算口径错误 | `diskj.rs`/`scope_api.rs`/`snapshot.rs` | 提交 `2664811`：保留旧结果+refreshing 并发拒绝+scan_id CAS；仅清洗 test-lab 并恢复 fallback_used；撤销 snapshot 反推 totals；incremental Arc CAS；仅在变更时重序列化 | `cleanup_r7_test` 4/4；Tauri lib 2215/clippy；核心测试全部重跑 | 已修复（自动化验证；最终 GUI 未复测） |
| AUDIT-G-03 | Low | unknown unattributed 近似口径、缓存 TTL、排除不存在路径大小写等 | 多文件 | 记录为已知限制（25） | — | 保留（非阻断，已说明） |

## 汇总

- Critical：发现 1（SAFE-01 非 UTF-8 误删风险）→ 已修复；OPEN_CRITICAL=0。
- High：发现/确认全部修复（见上），最终 GUI 未复验项单列 BLOCKED/PARTIAL；OPEN_HIGH=0（代码层面未留已知高危缺陷）。
- Medium：全部修复或记录限制；OPEN_MEDIUM=0。
- Low：保留约 6 项已披露限制（缓存 TTL/未知空间近似/快照下限/增量近似/排除不存在路径/刷新不可取消），不阻断但需后续验证。

## Final 续跑轮缺陷（2026-12-31）

| Defect ID | 级别 | 根因 | 修复 | 证据 | 状态 |
|---|---|---|---|---|---|
| R7-NODE-01 | Medium | 1,000,000 节点上限耦合扫描截断/导航/复用；统计可能被 UI 节点数污染 | `tree_node_limit` 只省略导航树节点（`tree_truncated/tree_nodes_omitted`+UI 警告，遍历统计与快照记录完整）；detached `WalkedDir` 聚合；`record_limit` 4M 记录产生 `snapshot_record_limit_truncated` 诚实 PARTIAL 且拒绝复用；`partial_reason=node_limit_truncated` 不用于导航截断 | `r7_node_limit_refresh_test`；R7-SCOPE 33/33；PERF 30k/150k/500k；最终审计修正 L4 | FIXED |
| R7-REFRESH-01 | High | 多根取消未共享 `WalkCtx.cancelled`，取消后误报 completed | 所有遍历共享取消；终态 cancelled 一致 | `r7_node_limit_refresh_test`；PERF cancel | FIXED |
| R7-REFRESH-02 | High | 刷新将权限/IO/特殊路径/root 变化/记录上限当作删除计划 | `plan_incremental_refresh` 中止保留快照并返回明确原因；挂载边界/package/git 传播 | core/Tauri 刷新测试；R7-REFRESH 16/16 | FIXED |
| R7-REFRESH-03 | Medium | 刷新锁内 clone 整树/大目录峰值；提交无 generation/op CAS | 根替换/非根 tombstone 压缩；`try_write` 取消；锁内 `Arc::ptr_eq`+generation/op 校验；scope 刷新单飞/取消；覆盖同步 | R7-REFRESH：240k cancel 538/559ms、delta 0.1 MiB；CAS 测试 | FIXED |
| R7-REFRESH-04 | Medium | 刷新期间可改 scope/全量扫描竞争共享快照 | 后端拒绝 scope_set/start_disk_scan；前端禁用并标记派生 stale/提示 | R7-REFRESH 16/16；统一候选 Debug+Release 复验 | FIXED |
| R7-SAFE-01 | High | 计划身份未校验/解析后排除路径缺失/死 recovery_required fallback 破坏对账 | ScanIdentity 捕获与计划/执行校验；resolved/canonical 排除；移除死 fallback；RecoveryRequired 头标+启动 reconcile | `closure_fault_tests` 8/8；`cleanup_fault_injection_test` 10/10；`cleanup_r7_test` 8/8 | FIXED |
| R7-I18N-01 | High | 英文 UI 仍显示后端中文 notes/errors、模板 exact key 不命中、全局子串替换半译 | 扩展 localizeBackendText 精确/正则映射；所有 error/reason/notes 经本地化；安全整段 token 替换；Smart blockedReason；13 unit tests | R7-VISUAL 13/13 Debug+Release；UI-01 17/17；vitest 1102 | FIXED |
| R7-UI-01 | Medium | Smart 扫描无取消/轮询 120s 静默退出、多根根节点显示、空路径 Reveal | 新增 `cleanup_smart_scan_cancel` + 取消按钮；轮询至终态；根名/Reveal 修复；bindings 重生成无 diff | bindings 无 diff；tsc/eslint；R4 75/75；CROSSMOD | FIXED |
| R7-SCRIPT-01 | High | 验收脚本恒真/空过/竞态/路径/计数/AX/外部生产进程 sentinel 误报 | 收紧 fixture/断言/精确字段/AX 空格/分页批量 purge/精确进程匹配/外部生产进程仅运行路径归属/新增 verify 脚本 | 84 场景 clean PASS；verify_final_evidence.py | FIXED |

### 最终候选审计状态
- OPEN_CRITICAL = 0；OPEN_HIGH = 0；OPEN_REQUIRED_MEDIUM = 0；OPEN_LOW = 6（见 `25-known-limitations.md`）。
- 独立最终审计结果与任何额外修复记录见 `20-independent-review.md`（在最终复核后追加）。


### 最终独立只读审计（2026-12-31）与修复
- 证据审计（A）与产品安全审计（B）均得出结论：无 OPEN Critical/High/Required Medium 数据安全问题；发现 1 项需修正的文档-代码语义不一致（导航树截断被错误描述为 partial_reason 且拒绝复用）及若干非阻塞 Medium/Low。
- 处理：L4/05/21/02/final-closure 文档已按实际代码语义修正（导航树物化上限仅披露不污染统计/快照；记录上限独立 PARTIAL/不复用）；L7–L12 非阻塞限制已如实写入 `25-known-limitations.md`；证据侧已补存统一候选 6 份结果（`evidence/post-merge-unified-results.json`）、历史 454 映射（`evidence/historical-454-mapping.json`）、E2 视觉截图，并强化 `verify_final_evidence.py`（按 evidence commit blob 校验 helper/依赖、E2E 按 build、统一结果、映射、个人路径、premerge 严格 pending）。
- 审计剩余非阻塞弱断言/边界见 `25-known-limitations.md` L7–L12；未发现需要修改产品源码的已证实错误删除/不可恢复路径。
