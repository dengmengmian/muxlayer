# 真实 macOS 验收结果（Debug 候选 4d3033f）

- 环境：macOS 27.3.1 (26C91) arm64；真实 Apple Silicon；隔离 lab `/private/tmp/muxlayer-cleanup-r3-final-final-8334`（HOME/TMPDIR 隔离）+ 真实 HOME 只读（独立数据目录 ID 后删除）。
- Debug 构建：`MUXLAYER_DATA_DIR_ID=com.mengmian.agentgate.cleanup-r3-final pnpm tauri build --debug --bundles app --no-sign --config '{"bundle":{"createUpdaterArtifacts":false}}'`；二进制 SHA-256 `54c0801caf165bf712c5ad6770c7e3b5e7b907a648685f5f1b9fb3a9ab5202ca`。

| 场景 | 结果 | 检查数 |
|---|---|---:|
| R3-01..08（应用发现/运行保护/关联/卸载/官方卸载器/损坏/残留/额外目录） | PASS | 86/86 |
| R4-01..04（规则正反向/浏览器缓存/运行守卫/废纸篓清空） | PASS | 75/75 |
| R5-DISK-01..02（树/Treemap/刷新/取消/切换） | PASS | 42/42 |
| R5-LARGE-01..02（大文件/保护/批量/过期跳过/隔离恢复/排除/取消） | PASS | 36/36 |
| R5-DUP-01..02（分组/保留/批量/取消/保留副本保护/恢复） | PASS | 63/63 |
| R6-01..02（只读启动项/能力矩阵/深链/重复刷新） | PASS | 29/29 |
| Q-01（隔离区确认清空/释放统计/历史/重启持久化） | PASS | 19/19 |
| CROSS-01（跨模块 stale/共享保护/恢复同步/设置共享规则） | PASS | 25/25 |
| UI-01（双主题/中英文/1024-1440 尺寸/无溢出/焦点/Escape） | PASS | 17/17 |
| SFTOOL-01（冷启动/页面/刷新/后台/并发全程无 sfltool/特权子进程） | PASS | 14/14 |
| STAB-01（重复扫描/5 次取消/快速切页/退出重启/资源释放） | PASS | 28/28 |
| REAL-01（真实 HOME 只读扫描：应用/智能/磁盘/大文件/重复/启动项；生产数据/LaunchAgents 哨兵不变；隔离目录清理） | PASS | 20/20 |
| R2.3 Desktop 重放（新生成 R2.3 lab：空状态/根目录/扫描快照/重启恢复/重扫/计划取消零删除/真实轻量清理+二进制运行+重建/历史） | PASS | 14/14 |

说明：
- 屏幕休眠导致的显示坐标变化曾造成一次 SFTOOL/STAB/REAL 重跑，均在屏幕唤醒并保持常亮后通过；非产品缺陷。
- R2.3 重放覆盖上表 14 项关键真实路径；历史 36 场景中 worktree/多生态/大计划/故障注入等由 Core/Tauri/Frontend 自动化测试覆盖（详见 `dev/cleanup-r3-final/progress.md` 与 s_r23.py notes），未全部通过 Desktop 重放。
- 发布候选（Release Desktop）验收结果见 `performance.md` 与 `final-gates.json`。

## Release Desktop（本地 `--no-sign`，SHA-256 `66d10a4fc2ef549c15870d848cadae439dd5454c08cbcd6108fe14084e6312fa`）
- `PERF-RELEASE` PASS 6/6（冷启动 median 693.7ms 峰值 RSS 138.7MB；应用 8319.5ms；智能 1896.9ms；磁盘 30k 6802.6ms；取消 436.1ms；大文件 1305.0ms；重复 2004.5ms；apps RSS 峰值采样异常 13.3GB 见 known-limitations）。
- Release R6-01 PASS 23/23；R6-02 在“打开系统设置”后脚本导航超时（System Settings 抢占焦点），未完成 Release 全量功能场景套件（Debug 已覆盖 454 项）。

## 独立验收审计（Audit E）披露
- 已验证 28 个 Debug 场景 result.json 全 pass、计数与本文一致、绑定 4d3033f/54c0801c…；产品无 sfltool/sudo/特权 helper；破坏性操作限于 /tmp lab。
- 已修正：bindings.ts 测试自动再生成差异提交；门禁状态如实降级（PERFORMANCE/RELEASE/PARTIAL、R2.3 范围、恒真断言/重跑/容差披露）。
- REAL-01 真实 HOME 只读测试期间，WebKit 真实应用标识目录（~/Library/WebKit/com.mengmian.agentgate）可能被窗口初始化写入 localstorage；Application Support 生产 DB/WAL/目录与 LaunchAgents 哨兵未变，隔离测试 Application Support 目录已删除；该 WebKit 副作用已披露，未删除生产 WebKit 数据。
