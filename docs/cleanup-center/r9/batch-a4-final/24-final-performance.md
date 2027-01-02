# F6.2 最终真实基准复测（3 轮）

## 测试条件与限制
- 候选 `3583e39` Release；Apple M3/8核/16GiB；macOS 26.6.2；每个扫描新临时 appdata；真实数据只读。
- 三轮在同一工作机顺序执行（另运行了其他测试/文档编辑，系统负载与自然文件变化未完全隔离；内部盘范围包含 `/private/tmp`，Round 2 期间有并行测试临时项目进入扫描范围，Round 2 internal 出现 cargo_metadata 83 次，为受污染轮次，已保留未剔除）。
- `first_result_ms` 为协调器 metrics 字段（含枚举期预览机制），不是 Desktop 渲染时间；真实渲染仍 BLOCKED。
- 完整原始脱敏 JSON：`evidence/real-benchmarks-rounds.json`。

## 真实开发目录
| 轮次 | state | wall ms | index ms | derive ms | first_result ms | 子进程 | 峰值 RSS MiB | 自然复扫 wall ms | 自然复扫子进程 | 自然复扫 RSS MiB |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | partial | 17460 | 9288 | 866 | 25 | 94 | 327.2 | 39 | 0 | 265.4 |
| 2 | partial | 17126 | 9474 | 802 | 20 | 94 | 323.3 | 3606 | 11 | 374.0 |
| 3 | partial | 21012 | 13252 | 878 | 21 | 94 | 386.6 | 13155 | 11 | 837.7 |

- 首扫 wall median/min/max：{'median': 17460, 'min': 17126, 'max': 21012, 'runs': [17460, 17126, 21012]}
- 索引 median/min/max：{'median': 9474, 'min': 9288, 'max': 13252, 'runs': [9288, 9474, 13252]}
- derive median/min/max：{'median': 866, 'min': 802, 'max': 878, 'runs': [866, 802, 878]}
- 子进程 median/min/max：{'median': 94, 'min': 94, 'max': 94, 'runs': [94, 94, 94]}
- 峰值 RSS MiB median/min/max：{'median': 327.2, 'min': 323.3, 'max': 386.6, 'runs': [327.2, 323.3, 386.6]}
- 自然复扫 wall median/min/max：{'median': 3606, 'min': 39, 'max': 13155, 'runs': [39, 3606, 13155]}
- 自然复扫子进程 median/min/max：{'median': 11, 'min': 0, 'max': 11, 'runs': [0, 11, 11]}
- Round 1 模块：{'dev': 'done', 'disk': 'done', 'dupes': 'done', 'large': 'done', 'smart': 'done'}；module_ms={'dev': 7271, 'disk': 866, 'dupes': 1845, 'large': 1845, 'smart': 1954}；主要进程原因={'cargo_metadata': 42, 'cargo_version_env': 5, 'developer_scan': 1, 'ecosystem_probe:go:env': 1, 'ecosystem_probe:go:version': 1, 'ecosystem_probe:npm:--version': 1, 'ecosystem_probe:pnpm:--version': 1, 'ecosystem_probe:python3:-I': 2, 'ecosystem_probe:uv:--version': 1, 'ecosystem_probe:uv:cache': 1, 'ecosystem_probe:yarn:--version': 1, 'git_ls_files': 11, 'git_worktree': 23, 'pkgutil_receipts': 1, 'scan_coordinator': 1}
- Round 2 模块：{'dev': 'done', 'disk': 'done', 'dupes': 'done', 'large': 'done', 'smart': 'done'}；module_ms={'dev': 6812, 'disk': 802, 'dupes': 1986, 'large': 1987, 'smart': 2092}；主要进程原因={'cargo_metadata': 42, 'cargo_version_env': 5, 'developer_scan': 1, 'ecosystem_probe:go:env': 1, 'ecosystem_probe:go:version': 1, 'ecosystem_probe:npm:--version': 1, 'ecosystem_probe:pnpm:--version': 1, 'ecosystem_probe:python3:-I': 2, 'ecosystem_probe:uv:--version': 1, 'ecosystem_probe:uv:cache': 1, 'ecosystem_probe:yarn:--version': 1, 'git_ls_files': 11, 'git_worktree': 23, 'pkgutil_receipts': 1, 'scan_coordinator': 1}
- Round 3 模块：{'dev': 'done', 'disk': 'done', 'dupes': 'done', 'large': 'done', 'smart': 'done'}；module_ms={'dev': 6846, 'disk': 879, 'dupes': 2012, 'large': 2028, 'smart': 2121}；主要进程原因={'cargo_metadata': 42, 'cargo_version_env': 5, 'developer_scan': 1, 'ecosystem_probe:go:env': 1, 'ecosystem_probe:go:version': 1, 'ecosystem_probe:npm:--version': 1, 'ecosystem_probe:pnpm:--version': 1, 'ecosystem_probe:python3:-I': 2, 'ecosystem_probe:uv:--version': 1, 'ecosystem_probe:uv:cache': 1, 'ecosystem_probe:yarn:--version': 1, 'git_ls_files': 11, 'git_worktree': 23, 'pkgutil_receipts': 1, 'scan_coordinator': 2}

## 真实 HOME
| 轮次 | state | wall ms | index ms | derive ms | first_result ms | 子进程 | 峰值 RSS MiB | 自然复扫 wall ms | 自然复扫子进程 | 自然复扫 RSS MiB |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | partial | 56908 | 41107 | 2887 | 31 | 114 | 748.3 | 8053 | 2 | 987.9 |
| 2 | partial | 74810 | 57647 | 3158 | 28 | 114 | 701.7 | 29793 | 52 | 569.8 |
| 3 | partial | 63148 | 47362 | 2867 | 231 | 114 | 775.4 | 18021 | 52 | 1005.5 |

- 首扫 wall median/min/max：{'median': 63148, 'min': 56908, 'max': 74810, 'runs': [56908, 74810, 63148]}
- 索引 median/min/max：{'median': 47362, 'min': 41107, 'max': 57647, 'runs': [41107, 57647, 47362]}
- derive median/min/max：{'median': 2887, 'min': 2867, 'max': 3158, 'runs': [2887, 3158, 2867]}
- 子进程 median/min/max：{'median': 114, 'min': 114, 'max': 114, 'runs': [114, 114, 114]}
- 峰值 RSS MiB median/min/max：{'median': 748.3, 'min': 701.7, 'max': 775.4, 'runs': [748.3, 701.7, 775.4]}
- 自然复扫 wall median/min/max：{'median': 18021, 'min': 8053, 'max': 29793, 'runs': [8053, 29793, 18021]}
- 自然复扫子进程 median/min/max：{'median': 52, 'min': 2, 'max': 52, 'runs': [2, 52, 52]}
- Round 1 模块：{'dev': 'done', 'disk': 'done', 'dupes': 'done', 'large': 'done', 'smart': 'done'}；module_ms={'dev': 12846, 'disk': 2887, 'dupes': 1876, 'large': 1892, 'smart': 2080}；主要进程原因={'cargo_metadata': 48, 'cargo_version_env': 5, 'developer_scan': 1, 'ecosystem_probe:go:env': 1, 'ecosystem_probe:go:version': 1, 'ecosystem_probe:npm:--version': 1, 'ecosystem_probe:pnpm:--version': 1, 'ecosystem_probe:python3:-I': 2, 'ecosystem_probe:uv:--version': 1, 'ecosystem_probe:uv:cache': 1, 'ecosystem_probe:yarn:--version': 1, 'git_ls_files': 13, 'git_worktree': 35, 'pkgutil_receipts': 1, 'scan_coordinator': 2}
- Round 2 模块：{'dev': 'done', 'disk': 'done', 'dupes': 'done', 'large': 'done', 'smart': 'done'}；module_ms={'dev': 13908, 'disk': 3159, 'dupes': 1885, 'large': 1901, 'smart': 1993}；主要进程原因={'cargo_metadata': 48, 'cargo_version_env': 5, 'developer_scan': 1, 'ecosystem_probe:go:env': 1, 'ecosystem_probe:go:version': 1, 'ecosystem_probe:npm:--version': 1, 'ecosystem_probe:pnpm:--version': 1, 'ecosystem_probe:python3:-I': 2, 'ecosystem_probe:uv:--version': 1, 'ecosystem_probe:uv:cache': 1, 'ecosystem_probe:yarn:--version': 1, 'git_ls_files': 13, 'git_worktree': 35, 'pkgutil_receipts': 1, 'scan_coordinator': 2}
- Round 3 模块：{'dev': 'done', 'disk': 'done', 'dupes': 'done', 'large': 'done', 'smart': 'done'}；module_ms={'dev': 12876, 'disk': 2867, 'dupes': 1860, 'large': 1876, 'smart': 1968}；主要进程原因={'cargo_metadata': 48, 'cargo_version_env': 5, 'ecosystem_probe:go:env': 1, 'ecosystem_probe:go:version': 1, 'ecosystem_probe:npm:--version': 1, 'ecosystem_probe:pnpm:--version': 1, 'ecosystem_probe:python3:-I': 2, 'ecosystem_probe:uv:--version': 1, 'ecosystem_probe:uv:cache': 1, 'ecosystem_probe:yarn:--version': 1, 'git_ls_files': 13, 'git_worktree': 35, 'pkgutil_receipts': 1, 'scan_coordinator': 2}

## 真实内部盘
| 轮次 | state | wall ms | index ms | derive ms | first_result ms | 子进程 | 峰值 RSS MiB | 自然复扫 wall ms | 自然复扫子进程 | 自然复扫 RSS MiB |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | partial | 87625 | 67933 | 4273 | 20 | 115 | 1145.2 | 24623 | 52 | 1490.4 |
| 2 | partial | 88840 | 68867 | 4176 | 17 | 150 | 1141.5 | 24964 | 52 | 1472.5 |
| 3 | partial | 86314 | 66975 | 4204 | 19 | 115 | 1103.2 | 25012 | 52 | 1450.9 |

- 首扫 wall median/min/max：{'median': 87625, 'min': 86314, 'max': 88840, 'runs': [87625, 88840, 86314]}
- 索引 median/min/max：{'median': 67933, 'min': 66975, 'max': 68867, 'runs': [67933, 68867, 66975]}
- derive median/min/max：{'median': 4204, 'min': 4176, 'max': 4273, 'runs': [4273, 4176, 4204]}
- 子进程 median/min/max：{'median': 115, 'min': 115, 'max': 150, 'runs': [115, 150, 115]}
- 峰值 RSS MiB median/min/max：{'median': 1141.5, 'min': 1103.2, 'max': 1145.2, 'runs': [1145.2, 1141.5, 1103.2]}
- 自然复扫 wall median/min/max：{'median': 24964, 'min': 24623, 'max': 25012, 'runs': [24623, 24964, 25012]}
- 自然复扫子进程 median/min/max：{'median': 52, 'min': 52, 'max': 52, 'runs': [52, 52, 52]}
- Round 1 模块：{'dev': 'done', 'disk': 'done', 'dupes': 'done', 'large': 'done', 'smart': 'done'}；module_ms={'dev': 15348, 'disk': 4273, 'dupes': 5818, 'large': 1979, 'smart': 2175}；主要进程原因={'cargo_metadata': 48, 'cargo_version_env': 5, 'developer_scan': 1, 'ecosystem_probe:go:env': 1, 'ecosystem_probe:go:version': 1, 'ecosystem_probe:npm:--version': 1, 'ecosystem_probe:pnpm:--version': 1, 'ecosystem_probe:python3:-I': 2, 'ecosystem_probe:uv:--version': 1, 'ecosystem_probe:uv:cache': 1, 'ecosystem_probe:yarn:--version': 1, 'git_ls_files': 13, 'git_worktree': 35, 'pkgutil_receipts': 1, 'scan_coordinator': 2}
- Round 2 模块：{'dev': 'done', 'disk': 'done', 'dupes': 'done', 'large': 'done', 'smart': 'done'}；module_ms={'dev': 15737, 'disk': 4176, 'dupes': 5879, 'large': 2045, 'smart': 2250}；主要进程原因={'cargo_metadata': 83, 'cargo_version_env': 5, 'developer_scan': 1, 'ecosystem_probe:go:env': 1, 'ecosystem_probe:go:version': 1, 'ecosystem_probe:npm:--version': 1, 'ecosystem_probe:pnpm:--version': 1, 'ecosystem_probe:python3:-I': 2, 'ecosystem_probe:uv:--version': 1, 'ecosystem_probe:uv:cache': 1, 'ecosystem_probe:yarn:--version': 1, 'git_ls_files': 13, 'git_worktree': 35, 'pkgutil_receipts': 1, 'scan_coordinator': 2}
- Round 3 模块：{'dev': 'done', 'disk': 'done', 'dupes': 'done', 'large': 'done', 'smart': 'done'}；module_ms={'dev': 15070, 'disk': 4204, 'dupes': 5753, 'large': 1901, 'smart': 2095}；主要进程原因={'cargo_metadata': 48, 'cargo_version_env': 5, 'developer_scan': 1, 'ecosystem_probe:go:env': 1, 'ecosystem_probe:go:version': 1, 'ecosystem_probe:npm:--version': 1, 'ecosystem_probe:pnpm:--version': 1, 'ecosystem_probe:python3:-I': 2, 'ecosystem_probe:uv:--version': 1, 'ecosystem_probe:uv:cache': 1, 'ecosystem_probe:yarn:--version': 1, 'git_ls_files': 13, 'git_worktree': 35, 'pkgutil_receipts': 1, 'scan_coordinator': 2}

## Controlled benchmark（fixture）
- first_full: wall_ms=1834 scan_wall_ms=None total_ms=None refresh_ms=None subprocess=13 modules={'dev': {'message': None, 'state': 'done'}, 'disk': {'message': None, 'state': 'done'}, 'dupes': {'message': None, 'state': 'done'}, 'large': {'message': None, 'state': 'done'}, 'smart': {'message': None, 'state': 'done'}} reuse={'dev': 'changeset_truncated', 'disk': 'derived_from_index', 'dupes': 'changeset_truncated', 'large': 'changeset_truncated', 'smart': 'changeset_truncated'}
- settled_no_change: wall_ms=4 scan_wall_ms=None total_ms=None refresh_ms=None subprocess=0 modules={'dev': {'message': 'unchanged', 'state': 'skipped'}, 'disk': {'message': 'unchanged', 'state': 'skipped'}, 'dupes': {'message': 'unchanged', 'state': 'skipped'}, 'large': {'message': 'unchanged', 'state': 'skipped'}, 'smart': {'message': 'unchanged', 'state': 'skipped'}} reuse={}
- single_ordinary_file: wall_ms=None scan_wall_ms=138 total_ms=154 refresh_ms=2 subprocess=1 modules={'dev': {'message': 'unaffected_by_changes', 'state': 'skipped'}, 'disk': {'message': None, 'state': 'done'}, 'dupes': {'message': 'unaffected_by_changes', 'state': 'skipped'}, 'large': {'message': 'unaffected_by_changes', 'state': 'skipped'}, 'smart': {'message': None, 'state': 'done'}} reuse={'dev': 'unaffected_by_changes', 'disk': 'derived_from_index', 'dupes': 'unaffected_by_changes', 'large': 'unaffected_by_changes', 'smart': 'affected_by_changes'}
- single_project_file: wall_ms=None scan_wall_ms=459 total_ms=482 refresh_ms=15 subprocess=11 modules={'dev': {'message': None, 'state': 'done'}, 'disk': {'message': None, 'state': 'done'}, 'dupes': {'message': 'unaffected_by_changes', 'state': 'skipped'}, 'large': {'message': 'unaffected_by_changes', 'state': 'skipped'}, 'smart': {'message': None, 'state': 'done'}} reuse={'dev': 'affected_by_changes', 'disk': 'derived_from_index', 'dupes': 'unaffected_by_changes', 'large': 'unaffected_by_changes', 'smart': 'affected_by_changes'}
- single_large_file: wall_ms=None scan_wall_ms=145 total_ms=159 refresh_ms=2 subprocess=1 modules={'dev': {'message': 'unaffected_by_changes', 'state': 'skipped'}, 'disk': {'message': None, 'state': 'done'}, 'dupes': {'message': None, 'state': 'done'}, 'large': {'message': None, 'state': 'done'}, 'smart': {'message': None, 'state': 'done'}} reuse={'dev': 'unaffected_by_changes', 'disk': 'derived_from_index', 'dupes': 'affected_by_changes', 'large': 'affected_by_changes', 'smart': 'affected_by_changes'}

## 目标对照（按中位数与最好轮次同时报告，不达标记 FAIL）
| 指标 | 目标 | 实际范围/中位数 | 判定 |
|---|---:|---|---|
| 开发目录完整扫描 | ≤15s | 17.13–21.01 / median 17.46s | FAIL |
| 开发目录索引 | - | 9.29–13.25 / median 9.47s | - |
| HOME 完整扫描 | ≤45s | 56.91–74.81 / median 63.15s | FAIL |
| HOME 索引 | ≤35s | 41.11–57.65 / median 47.36s | FAIL |
| 内部盘完整扫描 | ≤60s | 86.31–88.84 / median 87.62s | FAIL |
| 内部盘索引 | ≤45s | 66.97–68.87 / median 67.93s | FAIL |
| 开发目录子进程 | <150 | 94–94 / median 94 | PASS |
| HOME 子进程 | <200 | 114–114 / median 114 | PASS |
| 内部盘子进程 | <200 | 115–150 / median 115 | PASS |
| 开发目录峰值 RSS | 争取 ≤300MiB | 323.3–386.6 / median 327.2 MiB | FAIL |
| HOME 峰值 RSS | 争取 ≤450MiB | 701.7–775.4 / median 748.3 MiB | FAIL |
| 内部盘峰值 RSS | 争取 ≤500MiB | 1103.2–1145.2 / median 1141.5 MiB | FAIL |
| controlled 严格无变化 | ≤3s / 0 子进程 | 4ms / 0 proc | PASS |
| controlled 单普通文件 | ≤5s | 154ms | PASS |
| controlled 单项目 | ≤3s | 482ms | PASS |
| controlled 单大文件 | ≤5s | 159ms | PASS |
| 真实自然复扫小变化 | ≤5s | HOME 8.05–29.79s；内部盘 24.62–25.01s | FAIL |
| 点击扫描/取消反馈 | ≤200ms | 未在真实 Desktop 验证 | NOT_EXECUTED |
| 真实桌面渲染 | ≤3s | 会话锁屏 | BLOCKED |
