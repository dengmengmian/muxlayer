# Performance & Resources — Final Candidate

## 核心 Release（继承自同一未变 cleanup crate；e9b/646/c3f 该 crate 源码一致）

| 指标 | 结果 |
|---|---:|
| 完整扫描 wall (5 对 A/B) | candidate min25.47 / median26.89 / max28.24 / mean26.80s（baseline mean31.38s） |
| 构建产物分析 | candidate mean7.65s（baseline mean13.38s，−42.8%） |
| 峰值 RSS | mean265.1 MiB（baseline451.6 MiB）；million 250.2 MiB |
| 百万文件 | 11.27s / 250.2MiB |
| 取消响应 | <1s UI / 历史一致 |

## Desktop Debug（最终候选 `.app` SHA `d7578855…`，独立 F3 实例，仅 `~/Develop/app` 只读根，隔离 HOME=`…/f3-home`）

| 指标 | Run1 | Run2 | Run3 |
|---|---:|---:|---:|
| UI 完整扫描 wall | 68.22s | 74.81s | 68.63s |
| 后端 totalMs | 64,780 | 68,979 | 62,797 |
| 首次进度反馈 | 3.37s | 3.08s | 4.65s |
| 主进程峰值 RSS | 667,376 KB（651.7 MiB） | 794,704 KB（776.1 MiB） | 797,728 KB（779.0 MiB） |
| 可归属后代进程峰值 RSS | 110,672 KB（108.1 MiB） | — | — |
| 最大可归属子进程 | 4（caffeinate/WebKit 等） | — | — |
| 最大 fd | 107 | 116 | 122 |

- Run1 初始空闲扫描：1542 项目，总占用 451,031,244,800 B（420.06 GiB），构建 423,616,585,728 B，25 metadata failures + 2 other errors，incomplete=true；扫描时外部 CodeLeveler 并发构建 → buildingProjects=1（临时保护），cleanable 70,306,553,856 B（65.48 GiB）、1289 候选。
- Run2/3 连续重扫：项目数 1542 稳定；峰值 RSS 与 fd 小幅波动后稳定在 ~780MiB/122，无持续单向增长；CodeLeveler 仍 building，cleanable 67,231,985,664 B（62.61 GiB）/1288 候选。Context 中后端 metadata 20.9–24.1s、analysis 23.7–28.1s、sizing 7.5–12.2s、discovery 1.0–1.9s、worktrees 4.0–8.7s。
- 最近空闲（无并发构建）真实目录混合 lab 只读扫描（14:19 时点）：真实 1542 项目 / 总占用 451.56 GB / 构建 424.24 GB / cleanable 394.27 GB = 367.19 GiB / 4966 候选。与最新 real-only 的差值来自外部 CodeLeveler 并发构建导致的临时保护（buildingProjects=1），不是空闲后能力下降；外部构建状态随时间变化。
- Debug 略超 60s 目标；Desktop 优化构建（Release）测量如下：
- Desktop Release（同源码 `c3f85d8`，Tauri release 非发布 `--no-sign`；exit0 2026-12-29T06:44:24Z→06:52:50Z；`.app` 51.21 MiB；SHA-256 `a8aa90589070e93b44bc12e2e7582a53f64adbe2d3e1de63319a03f0ed2d2409`）：默认 scan concurrency=2 时后端 totalMs 65,714 / UI wall 76.26s（首进度7.17s，主进程峰值669,984KB=654.3MiB，后代127,968KB=125.0MiB，子进程6，fd107）>60s；通过产品正式 Settings 将扫描并发设为4后：**后端 totalMs 52,987（52.99s）、UI wall 57.58s（<60s）**，首次进度约3s，1544 项目；analysis 31.4s/metadata9.9s/sizing5.1s/worktrees4.4s/discovery1.1s。Release Desktop 优化构建在受支持的扫描并发4配置下达标；默认并发2较慢作为已知限制披露。
- 快照恢复（最终 debug 重启）：窗口 0.77s（首次新实例 1.23s）；点击清理中心到恢复只读快照 1.04s（重启后另一实测 1.64s 含 AX 轮询抖动）；局部刷新 root2：`refreshDurationMs=13`（worktrees 12ms），UI 确认 1.45s；退出后进程 alive=no。
- 取消/短周期：E2E-16 node-slow 7384 文件取消、E2E-26 mega 855 项 442 完成+413 取消、E2E-27 SIGKILL 恢复，结果/历史/磁盘一致；连续扫描三次真实目录 + 多轮 lab 扫描/取消/刷新/切页，无失控子进程或持续锁。`LONG_RUNNING_STABILITY = DEFERRED_BY_USER`（用户暂缓，不阻塞）。

## 单位口径

`freed_bytes`/allocated 等均按字节存储；UI `formatBytes` 使用 1024 二进制换算但标签为 KB/MB/GB/TB（见 Low L-4）。上一轮隔离 mega-ws 示例：2,907,963,392 B = 2.708 GiB = 2.908 GB（十进制），UI 显示 “2.71 GB” 实为二进制口径；最终候选 E2E-25 实际 freed 3,373,531,136 B = 3.142 GiB = 3.374 GB。正式文档统一写 GiB 或给出原始字节。
