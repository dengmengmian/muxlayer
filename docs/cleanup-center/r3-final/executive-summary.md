# Cleanup Center R3–Final 执行总结

> 日期：2026-12-29　分支：本地 main（`ff-only` 合入）　状态：核心功能与 Debug 真实验收通过；Release/性能门禁 PARTIAL

## 一、最终结论
- 已完成 R3 软件卸载/残留、R4 智能清理、R5 磁盘分析/大文件/重复文件/性能、R6 启动项只读诊断、隔离区/恢复/历史与统一 UI。
- Debug 真实 macOS Desktop 验收全部 PASS（隔离环境 + 真实 HOME 只读，合计 454 项真实检查）；自动化测试全绿（Core 177、root 1416、Tauri 2294、Frontend 1104）。
- 未达到全部门禁 PASS：Release 仅 PERF-RELEASE 6/6 + R6-01 23/23（PARTIAL）；性能时延达标但 apps 页面 RSS 异常未闭环（PARTIAL）；R2.3 Desktop 重放 14/36 关键场景（14/14 PASS，其余自动化覆盖）；英文残留约 6 条动态后端文案；若干审计残余见 known-limitations。
- 本地 main 已完成 `ff-only` 集成与合入后复验；临时资源已清理；未 push、未发布、未替换 `/Applications/MuxLayer.app`。
- 日常使用 READY（附限制）；正式发布 NOT READY（签名/公证/Updater 与上述 PARTIAL 未闭环）。

## 二、最终源码身份
| 项目 | 结果 |
|---|---|
| 初始 main | `a3517601a0d1bcad065ee52e1681488e012f510a` |
| R2.3 历史基线 | `c3f85d8041d117239d104efe7627901195656be4` |
| 产品提交 | `3737609`（Core）、`7bf1141`（Tauri）、`4d3033f`（Frontend） |
| 最终验收候选 tree | `5a0636812271bd59a1bd24631ac731e4e13dc013`（产品+生成 bindings 同步 `c32a7ce`） |
| 最终 main HEAD（本次总结提交前） | `6e24e7e29b3f9d5100473afb66ead42a6b95a67d` |
| 集成方式 | `git merge --ff-only` |
| Debug Desktop SHA-256 | `54c0801caf165bf712c5ad6770c7e3b5e7b907a648685f5f1b9fb3a9ab5202ca` |
| Release Desktop SHA-256 | `66d10a4fc2ef549c15870d848cadae439dd5454c08cbcd6108fe14084e6312fa` |

## 三、实际完成的产品能力
- **R3**：应用发现/详情/图标、关联文件证据 L1/L2/L3、共享容器与 Group Claims、系统/自身/运行中/官方卸载器/不完整 bundle 保护、普通/深度/自定义清理、独立残留扫描、隔离与恢复。
- **R4**：13 条智能规则、浏览器缓存仅缓存目录、日志/崩溃/临时（最小年龄硬下限）/安装包/残留、可取消扫描、分类/风险/建议选择、废纸篓显式确认清空。
- **R5**：真实卷概览、目录树聚合（硬链接/符号链接/APFS 包/分类/分页）、Treemap 联动下钻、取消/部分结果/局部刷新；大文件多目录/筛选/保护/批量/隔离恢复/共享排除；重复文件尺寸→指纹→SHA-256→逐字节校验、保留副本保护、硬链接组、O_NOFOLLOW。
- **R6**：只读 LaunchAgents/Daemons、应用辅助组件、孤儿/损坏配置、能力矩阵；**永不调用 sfltool/特权工具**；系统登录项引导系统设置。
- **基础能力**：统一文件计划（两阶段 journal、执行前重校验、保留副本复核、恢复冲突不覆盖、跨卷拒绝、purging/reconcile）、隔离区分页、历史真实状态/字节、共享保护设置、中英双语 UI 与主题/尺寸/键盘基线。

## 四、真实验收结果
| 验收项 | 通过 | 失败 | 跳过/未执行 | 阻塞 |
|---|---:|---:|---:|---:|
| Rust（root workspace） | 1416 | 0 | 37 ignored（既有） | 0 |
| Rust（muxlayer-cleanup） | 177 | 0 | 0 | 0 |
| Tauri | 2294 | 0 | 12 ignored（基线一致） | 0 |
| Frontend | 1104（80 files） | 0 | 0 | 0 |
| R2.3 Desktop 重放 | 14/14 | 0 | 其余 22 项由自动化套件覆盖 | — |
| R3 Desktop | 86/86 | 0 | 0 | 0 |
| R4 Desktop | 75/75 | 0 | 0 | 0 |
| R5 Desktop（磁盘/大文件/重复） | 42/42、36/36、63/63 | 0 | 0 | 0 |
| R6 Desktop（Debug） | 29/29 | 0 | 0 | 0 |
| 跨模块 CROSS-01 | 25/25 | 0 | 0 | 0 |
| 安全负控（SFTOOL/Q/REAL） | 14/14、19/19、20/20 | 0 | 0 | 0 |
| UI-01 | 17/17 | 0 | 0 | 0 |
| 稳定性 STAB-01 | 28/28 | 0 | 0 | 0 |
| Release Desktop | PERF-RELEASE 6/6、R6-01 23/23 | R6-02 脚本导航超时（系统设置抢焦点） | 其余 Release 全量场景未跑 | — |

## 五、性能结果（Desktop，3 样本中位数）
| 项目 | Debug | Release |
|---|---:|---:|
| 冷启动 | 672.6 ms（峰值 RSS 167.6 MB） | 693.7 ms（峰值 RSS 138.7 MB） |
| 应用发现/刷新 | 8368.5 ms | 8319.5 ms |
| 智能扫描 | 1888.8 ms | 1896.9 ms |
| 磁盘扫描 30k | 6767.4 ms | 6802.6 ms |
| 磁盘取消响应 | 1877.9 ms | 436.1 ms |
| 大文件扫描 | 1303.3 ms | 1305.0 ms |
| 重复文件扫描 | 2073.6 ms | 2004.5 ms |

Core：disk 30k Debug ~354ms / Release ~106ms；duplicate_scan Debug ~431ms / Release ~21ms；large ~0.1ms。
**已知异常**：apps 页面 RSS 采样出现 13.8GB（Debug）/13.3GB（Release）峰值及 1–4GB 稳态，未根因修复；性能门禁记 PARTIAL。

## 六、安全性结论
1. 未删除真实用户数据；2. 未卸载真实应用；3. 未修改真实系统设置（仅打开系统设置作导航，无开关修改）；4. 共享文件/共享容器受保护；5. 活动应用与构建目录受保护；6. 重复文件最后有效副本受保护（保留副本变化整组停止）；7. 隔离区恢复/冲突/跨卷/重启恢复已验证；8. 永久删除仅限显式确认的清空隔离区/废纸篓，不可恢复；9. 未发现 Critical/High 误删风险，残余见 known-limitations；10. 本轮功能无需额外权限、无 sudo/特权 helper。
- **披露**：REAL-01 真实 HOME 只读测试期间，WebKit 真实 bundle 标识目录的 localstorage 可能被窗口初始化写入；生产 Application Support DB/WAL/目录与 LaunchAgents 哨兵未变，隔离测试目录已删除。
- **sfltool 弹窗来源**：本轮主 Agent 现状探测执行约 5 次 `/usr/bin/sfltool dumpbtm`，非产品/脚本/测试。产品零调用；SFTOOL-01 14/14；未执行 `sfltool resetbtm`。

## 七、独立审计
| 审计 | 初始/修复 | 残余 |
|---|---|---|
| A 架构复用 | 主要复用/边界问题修复 | 少量重复实现/死代码 Low |
| B 文件系统安全 | 隔离/恢复、O_NOFOLLOW、保留副本、计划状态修复并加测试 | 极端 DB 写入失败传播、非 UTF-8/Low |
| C 产品 UX | 2 High / 4 Medium / 10 Low：废纸篓假成功、隐藏选中、全跳过误报、阈值/筛选、英文映射、无障碍等修复 | 约 6 条英文动态后端文案、少量 Low |
| D 性能可靠性 | 3 High / 多项 Medium：智能取消、磁盘根 id、隔离分页/reconcile、generation、launchctl 并行等 | apps RSS、disk 锁/克隆、重复哈希、DB 状态写入、非 macOS |
| E 独立验收 | 发现 bindings 过期/文档未提交、门禁高估、恒真断言、隐私、WebKit 副作用 → 已提交、降级门禁并披露 | Release 全量未跑、性能/内存、3 项脚本恒真断言未重写 |

## 八、Git 与工程收尾
- Commits：`3737609`、`7bf1141`、`4d3033f`、`c32a7ce`、`6e24e7e`；`feature/cleanup-r3-final` 已 ff-only 合入并删除。
- 已清理：所有 `/private/tmp/muxlayer-cleanup-r3-final-*`、`/tmp/muxlayer-cleanup-center-r2-3-*`、`/tmp/r3-*`、本轮 lab/RunningDemo/caffeinate/app 进程、真实 HOME 隔离测试 Application Support 目录。
- 保留：产品源码、测试/fixture 生成器、`docs/cleanup-center/r3-final/`、gitignored `docs/dev/cleanup-r3-final/` 账本与工具。
- 未 push、未 PR/Tag/Release、未替换 `/Applications/MuxLayer.app`。

## 九、已知限制
- 产品：英文约 6 条动态后端文案；计划关键 DB 状态写入失败少数路径未传播（reconcile 补偿）；启动项无 BTM 明细（系统设置引导）。
- 平台：APFS 克隆/快照/硬链接估算限制；系统组件/官方卸载器需系统或官方流程。
- 权限：不请求管理员权限；系统级操作由用户自行处理。
- 性能：apps RSS 异常未解决；disk 刷新锁/快照克隆；重复校验重复读取；基准非正式门槛。
- 未验证：Windows/Linux 未实编译验收；Release 全量功能场景未重跑。
- 延期：30 分钟长稳 `DEFERRED_BY_USER`（不阻塞本轮关闭）。
- 发布阻塞：签名/公证/Updater 未验证；性能/内存异常与 PARTIAL 门禁未闭环。

## 十、最终门禁
- 机器可读：`docs/cleanup-center/r3-final/final-gates.json`。
- 核心：R3/R4/R5 功能与安全门禁 PASS；`R2_3_REGRESSION_PASS` PASS_WITH_SCOPE；`INTERNATIONALIZATION_PASS` PASS_WITH_KNOWN_LIMITATION；`DEBUG_DESKTOP_ACCEPTANCE_PASS` PASS；`RELEASE_DESKTOP_ACCEPTANCE_PASS` **PARTIAL**；`PERFORMANCE_ACCEPTANCE_PASS` **PARTIAL**；`LOCAL_MAIN_INTEGRATION_PASS` / `POST_INTEGRATION_VERIFICATION_PASS` / `WORKTREE_AND_ARTIFACT_CLEANUP_PASS` PASS；`LONG_RUNNING_STABILITY = DEFERRED_BY_USER`；`OVERALL_RELEASE_READINESS = NOT READY`。

> 完整证据索引：`acceptance.md`、`performance.md`、`safety.md`、`known-limitations.md`、`architecture.md`、`user-guide.md`、`final-gates.json`。
