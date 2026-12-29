# 性能与资源

## Core（本机 Apple Silicon Debug/Release 基线）
- 见 `dev/cleanup-r3-final/tools/r3perf_core` 与 `core-perf-debug/release.json`：disk 30k debug median ~354ms / release ~106ms；duplicate_scan debug ~431ms / release ~21ms；large ~0.13ms/0.11ms；tree ~22ms。

## Desktop Debug（候选 4d3033f，`desktop-perf-debug.json`，每项 3 样本；scope: 78 apps / 30k disk / 30k cancel(+72k dense) / 6 large / dupes 0 groups）
| 项目 | median | min–max | 备注 |
|---|---:|---:|---|
| 冷启动 | 672.6 ms | 661.6–806.5 | 峰值 RSS 167.6 MB |
| 应用发现/刷新 | 8368.5 ms | 5443.9–8640.6 | 峰值 RSS 采样异常 13.8GB（见 known-limitations） |
| 智能扫描 | 1888.8 ms | 1852.6–1907.0 | RSS ~2228 MB |
| 磁盘扫描 30k | 6767.4 ms | 5025.0–6861.7 | RSS ~2238 MB |
| 磁盘取消响应 | 1877.9 ms | 1869.4–1883.5 | 含 AX 点击到已取消状态出现 |
| 大文件扫描 | 1303.3 ms | 1296.0–1306.4 | |
| 重复文件扫描 | 2073.6 ms | 2052.0–2075.8 | |

已知干扰：Debug 构建、AX 自动化开销、屏幕休眠曾影响一次测试（已唤醒重跑）；Apps RSS 异常需后续专项排查，不作为达标证据。

## 发布候选 Release（SHA-256 66d10a4f…，PERF-RELEASE 6/6 PASS）
| 项目 | median | min–max |
|---|---:|---:|
| 冷启动 | 693.7 ms | 677.6–1507.9 |
| 应用发现/刷新 | 8319.5 ms | 7740.3–8644.1 |
| 智能扫描 | 1896.9 ms | 1836.8–1910.1 |
| 磁盘扫描 30k | 6802.6 ms | 5076.4–6830.1 |
| 磁盘取消响应 | 436.1 ms | 432.4–1431.7 |
| 大文件扫描 | 1305.0 ms | 1296.9–1319.6 |
| 重复文件扫描 | 2004.5 ms | 1993.6–2018.8 |

Release 同样观测到 apps 页面 RSS 采样异常（峰值 13.3GB，随后 smart/disk 阶段 2.7–4.0GB，大文件/重复阶段 ~1.0GB）；未在本轮根因修复，`PERFORMANCE_ACCEPTANCE_PASS` 如实记为 PARTIAL。
