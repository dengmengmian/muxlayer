# R7 Final Closure（2026-12-30 续跑）

## 1. 结论
- GUI 解锁后完成最终候选 (product commit `f536f704`, tree `1f74f7c9`; Debug `1f330a9f…`, Release `7cea64dd…`) R7 核心真实验收：Scope/Memory/Perf(Release)/Real Full Disk 均 PASS，R6 焦点 Release PASS。
- **仍未合入 main**：R2.3 剩余 27/36 Desktop 场景、R3–R6 454 全矩阵、完整 DB 故障注入/负控、节点上限解耦/刷新取消、150k/500k 规模、完整视觉/i18n 矩阵未完成。按规范不提前合入、不输出 READY/CLOSED。

## 2. 本轮代码/工具修改（commits）
- `5b70672` app 发现动态并行调度；Debug 基础发现 6228→3265–4610ms。
- `b75171f` 轮询 100/150ms、overview TTL 60s、搜索 debounce 80ms。
- `f536f70` 页面重入复用已加载 scope。
- `f5c8d19` r3ui 快速 AX 探针 `hastext`/`press_text` + 性能/取消脚本测量修正。
- 后续脚本：s_r7_perf cancel/快速探针；s_r6 补 `import r3ui_lib as u`；s_r3 当前隔离标识适配；s_r7_scope 导航重试。
- 最终候选产品源码 `git diff f536f704..HEAD -- crates src src-tauri` 为空（仅 scripts/docs 后续提交）。

## 3. 最终候选真实验收（均已记录 envelope）
| 套件 | Debug | Release | 关键数据 |
|---|---|---|---|
| R7-SCOPE-01 | **33/33 PASS** | **33/33 PASS** | 默认整个 Mac、切换/排除/去重/部分权限/复用/3 副本移1留2/恢复/generation/持久化/生产 sentinel 0 |
| R7-MEM-01 | **15/15 PASS** | **15/15 PASS** | Debug peak 196.2/steady180.9/WebKit393.6/Idle175.3/初始3265ms/refresh914ms；Release peak159.2/steady149.6/WebKit394.5/Idle140.5/初始4576ms/refresh908ms；退出进程/WebKit释放；sentinel 0 |
| R7-PERF-30000 | 8/10（Debug dupes reuse 4616ms、filter adj 218ms 失败） | **10/10 PASS** | Release disk 903ms、feedback est 125ms、large reuse 308ms、dupes reuse 477ms、revisit 104ms、cancel 710ms、filter obs 243/adj199ms |
| R7-REAL-FULLDISK | **21/21 PASS** | **21/21 PASS** | Release: dirs 931,575 / files 4,523,694 / 705GB / logical 773GB / perm 930 / cloud 53,401 / unknown85.4GB / disk 117.3s / large1.11s / dupes15.3s(113组/2,923候选/53硬链接) / peak586.0MiB / WebKit403.1 / history0 / sentinel0；Debug: 931,731 / 4,524,830 / 708GB/776GB / disk122.2s / large1.08s / dupes288.1s / peak689.9 / WebKit414.5 / 阶段词 指纹/SHA-256/逐字节确认 |
| R6 Startup | 未跑 | **R6-01 23/23 + R6-02 7/7 PASS** | System Settings pid99876 前台后 restore_muxlayer_focus 成功，未关闭用户已有 Settings，无 sfltool/sudo 子进程，LaunchAgents 文件未变 |

## 4. 历史覆盖对账（独立只读审计）
- R2.3 36 场景：s_r23.py 仅覆盖 **9 个 ID 的子集（14 check）**；缺 27 ID（E2E-06~20、22~29、31、32、34 及完整 04/21/30/33/35/36）；需新写 Desktop 脚本，不能由单元测试替代。
- R3–R6：s_r3 86（已修 606 旧 bundle id 空过，未最终重放）；s_r4 75（可适配）；s_r5_disk/large/dupes 42/36/63、s_cross 25、s_stability 28、s_real_readonly 20 因 R7 Scope UI 改造静态不可用；s_r6 已修 import 且 Release 23+7 通过；s_sfltool 14 静态兼容未重跑；s_quarantine_history 19 依赖种子；s_ui 17 依赖活跃隔离区。详见本轮审计（已写入 defects/candidate ledger）。
- 3 处历史恒真此前已修；本轮又修复 R6 NameError、R3 bundle id 空过、取消 catch-pass、AX dump 测量污染；仍存在历史脚本条件空过（r23/r3/r4/r5/cross 等）未全部改写。

## 5. 仍未完成/不通过门禁
- R2.3 36 完整回归（PARTIAL）；R3–R6 454 完整矩阵（PARTIAL）；完整 DB 故障注入/ENOSPC/崩溃矩阵（PARTIAL）；节点上限 1M 解耦（未重构，仍可能截断丢范围；PARTIAL）；refresh 双树/无取消（PARTIAL）；incremental totals 基准口径（PARTIAL）；Debug perf 2 项（Debug-only；Release 达标）；150k/500k/1M 规模；完整视觉/深色/多窗口/i18n 矩阵；非 Cleanup UI 回归；最终独立复核本轮新候选（仅静态历史审计 + 既有 G/G2）。
- 因此 `LOCAL_MAIN_INTEGRATION` 保持未合入；分支/worktree 保留。

## 6. 清理
本轮新增临时 lab `/private/tmp/muxlayer-cleanup-r7-fc*`、`/private/tmp/muxlayer-cleanup-r3-final-r7fc`、日志与 caffeinate PID 将精确清理；测试 ID WebKit/Caches 已清；正式数据 sentinel 0 变化；未改 main、未 push、未发布。
