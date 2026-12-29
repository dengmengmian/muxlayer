# Final Candidate Validation — 36/36 on c3f85d8

最终候选 `c3f85d8041d117239d104efe7627901195656be4` / tree `c7b557ce637343025d0b458d2cf35c23571fd533`；最终 debug `.app` 主二进制 SHA-256 `d75788551b8da4898111838d0bbbf17acfa83453ce507853deee340ae5a959a8`；隔离 HOME `…/final-20261229-a/lab/home`；新隔离数据目录 `com.mengmian.agentgate.cleanup-r23-final`。所有场景截图/状态在 `docs/dev/cleanup-center-r2-3/evidence/final/desktop/screenshots/`（manifest）及 `scenarios/`。

| 场景 | 最终候选结果摘要 |
|---|---|
| E2E-01 | PASS 空态、无虚构、不扫 HOME |
| E2E-02 | PASS 原生 NSOpenPanel 真实添加重叠 python-app 根（4 根）→移除配置回 3 根，575 文件保持；重复 root-a 不新增 |
| E2E-03 | PASS 流式扫描 root-a（流式截图）→ root2 → root-b 全量 5.3s；UI 取消/过期/重扫恢复 |
| E2E-04 | PASS 搜索 pinned 1；排序按构建/总计选项；Cleanable filter 14；项目详情构成 |
| E2E-05 | PASS pinned190 Light 5项868KB Completed；1.90重建 `pinned-190-ok`/tests |
| E2E-06 | PASS rust-custom customdev 3项664KB；customdev/debug重建运行/test；final binary不变 |
| E2E-07 | PASS rust-missing-pin 1.96未安装只读 reason；rust-pin-conflict 保守只读；toolchain/settings不变 |
| E2E-08 | PASS demo-regen-root（1 regen ignored）移除，branch feature-regen-root 410f6d4 保留，11 worktrees/main intact |
| E2E-09 | PASS 计划后 README 修改→Skipped DIRTY，0删除，恢复后继续 |
| E2E-10 | PASS 3 worktree 跨两仓批量：2 completed + 1 failed；分支均保留 |
| E2E-11 | PASS node-web 2项260KB；npm offline + `node-web-ok dep-ok` |
| E2E-12 | PASS Go Build Cache 66MB→228B official；go build/run/test ok，cache重建 |
| E2E-13 | PASS python venv+__pycache__ 2项8.95MB；ghost.pyc 保留；重建venv `python-app-ok` |
| E2E-14 | PASS 11 cache entries；pip purge 4KB；Cargo/npm/Go mod/uv readonly，隔离 |
| E2E-15 | PASS Rust debug/release+Node+Python 6项10.1MB Completed 6/6；三生态重建运行 |
| E2E-16 | PASS node-slow 7384/50000 取消 partial，剩余42616；历史一致不续跑 |
| E2E-17 | PASS chmod0→incomplete/permissionDenied1；计划后删目标→Skipped DIR_CHANGED |
| E2E-18 | PASS 最终候选真实 ~/Develop/app 只读扫描（1542 project, incomplete metadata25/other2）；未清理，config root 移除 |
| E2E-19 | PASS rust-units-mixed 16 build units 218 files 10.8MB 发现与清理 |
| E2E-20 | PASS `.env`/handmade/user-note/escape-link 精确保持；deleted218 changed0 |
| E2E-21 | PASS 计划 dialog 关闭 0删除（history 12→目标441 files不变）；确认后清理成功 |
| E2E-22 | PASS Profile 不可整体清理→仅 unit asset；计划 provenance 文案（fingerprint/CGU/dSYM）；不重复计 |
| E2E-23 | PASS rust-shared 15项完成 freed12,222,464/shared663,552；final 新硬链接文案；重建 test ok |
| E2E-24 | PASS mega 1710项3.00GB plan dialog 6.6s 可读，关闭零删除 |
| E2E-25 | PASS mega 1710/1710 Completed，freed3,373,531,136B，files60320，tool保留；重建11s+720 suite ok |
| E2E-26 | PASS 重建后 mega 855项取消：442 completed(441+1partial)+413 cancelled，freed145,760,256B |
| E2E-27 | PASS SIGKILL node-slow 42616→36887，restart RecoveryRequired/Interrupted，无续跑；History UI |
| E2E-28 | PASS 并发 `cargo build` 持锁：3项 Skipped BUILD_IN_PROGRESS，0删除，target完整，build rc0 |
| E2E-29 | PASS 受限父目录 Git remove Permission denied→Failed/GIT_REMOVE_FAILED，0 skipped，提示部分修改不重试 |
| E2E-30 | PASS 重启快照只读恢复 1.04s（新实例首次 1.23s）；root2 局部刷新13ms/UI1.45s |
| E2E-31 | PASS rust-full 计划后加保护规则→过期横幅/计划清空/rescan protected；移除规则恢复 |
| E2E-32 | PASS 2项目12对象7.30MB；切 Worktrees/Global 不串；Clear selection 清空、0 勾选 |
| E2E-33 | PASS 清理后 Rescan 更新空间/历史行追加 18→19 |
| E2E-34 | PASS 列表 PageDown scroll y678→−1586；搜索 mega 2；Rust filter 30；clear恢复 |
| E2E-35 | PASS 重复清理 rust-release 6项3.29MB；rescan；历史追加 |
| E2E-36 | PASS 浅/深、中/English 真实切换；改中文深色重启后中文/3 roots/19 history/只读快照保持 |

补充：最终候选 E2E-30 在独立 F3 实例和 lab 实例均完成；视觉矩阵在 `evidence/final/screenshots/VISUAL-FINAL-*`（深英文 1280×800、1024×700、1440×900、中文深色设置/概览；浅色中文/English 从 E2E 初始/设置与旧截图延续但最终候选至少英文浅色 E2E 全流程与中文深色截图；低风险记录 L-4 单位标签）。
