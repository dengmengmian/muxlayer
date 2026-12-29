# 空间统计、大规模清理与真实目录只读

## 351.05 GiB 对账

- R2.2 probe `totals.cleanable_bytes = 376,935,657,472 B = 351.0487 GiB`（project only，`global_ms=0`）。摘要写“项目 350.86 + 全局 0.14 = 351.05”不成立：350.86 GiB=376,733,056,368 B，与 probe 相差 202,601,104 B；350.86+0.14=351.00≠351.05。结论：历史报告合计/口径错误；项目真实 351.05 GiB 不含全局，全局约 0.14 GiB 应单列。
- 本轮最终 Desktop 只读重扫（隔离环境、只读）：真实目录 1542 项目 / 381 仓库（snapshot totals 383−lab2） / 393 worktree（379 main+14 linked） / 项目总占用 435,279,593,472 B=405.39 GiB / 构建 408,009,560,064 B=380.0 GiB / cleanable 382,531,985,408 B=356.26 GiB（4409 候选）；metadataFailed=25、incomplete=true、buildingProjects=0、protectedProjects=2、permissionDenied=0。
- 分类（真实目录 top assets）：rust_build_artifacts 9 项 alloc 302.12GB / cleanable 273.50GB / 213,135 文件；node_modules 33 项 alloc 5.57GB / cleanable 2.98GB；node_cache 5 项 0.70GB；python_venv 1 项 0.23GB（需重装/联网，cleanable=false→阈值保守不计）；rust_profile_artifacts 1 项 11.5MB/10.5MB；未知/受保护由项目 residual 保留。CodeLeveler 314.78 GiB total / 310.56 build / 304.51 GiB cleanable / 3678 候选；MuxLayer/src-tauri 62.95 GiB total / 45.07 GiB cleanable / 518 候选（MuxLayer 主项目 5.77 GiB total / 3.25 GiB cleanable）。
- 对比 R2.2 351.05 GiB：本轮 356.26 GiB 增加约 5.21 GiB，来自外部项目持续构建（新增 Target/依赖）与统计口径（更细 build unit/SSD 分配）变化，不是删除/清理造成。全局缓存未纳入真实目录 Desktop 数（隔离 HOME 中 Go 66MB/pip 8KB 可清理）。

## 统一统计契约

| 口径 | 含义 | 实现 |
|---|---|---|
| Logical | 文件逻辑大小 st_size | 快照/报表参考 |
| Allocated | st_blocks×512 分配估算 | 候选/计划预计 |
| Deduplicated Allocated | 硬链接按 inode 去重 | scan/accounting |
| Reclaimable Estimate | nlink≤1 分配块；共享块单列不进计划预计 | plan dialog 明确文案 |
| Selected | 当前选择预计释放 | 底部汇总/计划 |
| Quarantined | 本期无隔离区 | N/A |
| Observed Volume Delta | 执行前后 statfs 可用差仅参考 | 结果/历史显示“参考，不保证等于” |

- 执行 `freed_bytes` 在实际 unlink 时按 live nlink：≤1 计入 freed，>1 计入 shared_hardlink_bytes（“删除时仍与其他链接共享的硬链接块”）；因此联合清理时先删的链接记 shared、最后链接记 freed（rust-shared 实测 planned 11,558,912 B→freed 12,222,464 B，差 663,552 B；final 分支已修正文案不再称“未计入”）。
- 不宣称 unlink 字节=精确物理释放；UI 使用“已清理文件计入空间（累计分配估算）”，卷 delta 为参考。
- 去重/重叠：Incremental/Profile/deps 重叠由 backend 二选一（rust-cdylib/rust-units-mixed profile blocked 时 only unit asset 候选，不双计）；父/子根项目去重（root-a+python-app 子根仍 51 项目）；Node 嵌套/全局缓存白名单/跨卷等由核心测试与隔离 E2E 覆盖。

## 大规模真实清理/重建（mega-ws 120-crate workspace, cargo 1.95.0）

- C4 pre-state：2004 units（debug 1736+release 268），33,348 files（含 residual unknown/protected），3.1 GiB；C5 六轮：only-inc / only-units / full-profile / mixed-partial / custom-split / multiver 全部 exit0、protected 文件哈希不变、重建/测试/运行 exit0（700/700 tests passed）。
- Desktop E2E-25：1709 项（1708 incremental + 1 unit asset 1736 units /31592 文件）、before 62,035 文件/2,933,688,869 logical→after 3,471 文件；history Completed 1709/1709/0 skip/0 fail，freed 2,907,963,392 B，planned 2,750,676,992 B，shared 157,286,400 B，observed +2,935,255,040 B；files_deleted 58,564 == 磁盘文件差；protected `.env`（内容 `R23_MEGA_SECRET=keep`）与 fake-*.rlib 保留、deps 余 52 entries、fp 空。重建 `cargo build --workspace --tests --bins` 10.67s，`cargo test --workspace` 211s/720 个 suite ok；`./target/debug/tool` 输出 ok。
- E2E-26 大批量取消：855 项确认后取消，445 completed + 1 partially_completed + 409 cancelled，freed 148,992,000 B，files_deleted 6,957；history status Cancelled；无失败项被跳过掩盖。
- 硬链接/取消/崩溃历史与 UI 账目一致（Pinned190 5 项 868KB/共享 268KB；customdev 3 项 664KB/共享 44KB；node-slow 取消 48.4MB、剩余文件数一致）。

## 临时清理

本轮唯一清理范围：`/tmp/muxlayer-cleanup-center-r2-3-r23-20261229-0945` 实验根（lab roots/rounds/benchmarks/isolated HOME/caches）、`/tmp/muxlayer-cleanup-center-r2-3-probe`、/tmp 下本轮日志与标记、已合入的本地开发分支。未删除用户项目/缓存/工具链/正式数据库/正式 App。清理结果见 final-candidate.md。
