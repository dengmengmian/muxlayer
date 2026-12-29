# 应用管理内存根因与治理

## 1. 历史异常与测量有效性

历史 R3–Final 数据：冷启动 RSS 167.6 MB(Debug)/138.7 MB(Release)，应用页峰值 RSS **13.8GB/13.3GB**，稳态 **1–4GB**，刷新 8368.5/8319.5ms。

审计 A（Application Memory & Native Performance）复核：

- 测量 PID 正确（MuxLayer 主进程），非 WebKit/测试 runner 混算；`ps -o rss=` 值有效；未发现单位错误、PID 复用或共享内存重复统计。
- **13GB 峰值真实来自主进程 RSS**，不是单位或采样错误；也非虚存/Physical Footprint 混淆。
- 根因定位在 `src-tauri/src/cleanup/platform.rs::app_icon_data_url`：
  - `NSWorkspace.iconForFile` 返回/解码 **1024×1024 全尺寸 TIFF/PNG**，单图标内存约 **70–158MB**；
  - `spawn_blocking` 中没有 `autoreleasepool`，临时 NSImage/CGImage/NSData 不能及时释放，堆积成 GB 级峰值；
  - App 发现后前端并发发起 ~78 个图标 IPC，进一步放大并发解码与 IPC 序列化；
  - AppKit/IconServices 自身缓存造成稳态 1–4GB（主进程 RSS 长期偏高）；
  - 前端图标缓存无上限，重复进入/刷新继续持有。
- 刷新 8.3s 另有独立根因：`path_size` 全量遍历 635k 文件（3–4.5s）+ codesign entitlements 串行（1.6s）+ `mdls`（0.9s）+ 签名探测（0.4s）。

## 2. 修复

| 方向 | 修复 |
|---|---|
| 图标解码 | `objc2::rc::autoreleasepool` 包裹；`CGImageForProposedRect(context:hints:)` 按实际显示尺寸生成 **88×88pt** 缩略图；`NSBitmapImageRep::initWithCGImage` 输出压缩 PNG data URL 而非全尺寸 TIFF/大图 |
| 图标缓存 | Rust 后端有界 **256** 缓存 + 串行 mutex 限制并发解码；前端 LRU **256**，失败结果不缓存；页面退出后不再保留旧引用 |
| 应用刷新 | `probe_signature`/`probe_app_groups`/`path_size` 按路径+mtime_ms+ino 做有界缓存（512），`collect_group_claims` 与 `discover_apps` workers 6；`mdls_last_used` 加 5s TTL 且不缓存 `None`（避免“最近使用”整会话陈旧） |
| 前端资源 | 页面隐藏不保留超限图标；详情按需；重复进入复用缓存 |
| Tauri 其它 | 磁盘/大文件/重复文件查询改为 Arc 不可变结果 + 分页，不再整快照 clone；扫描开始释放旧树与共享快照 |

## 3. 优化后实测（pre-final Debug 二进制 9a6c1efb…）

证据：`R7-MEM-01-DEBUG` 13/13 PASS（真实用户应用只读发现；镜像隔离 HOME；采样 0.1s；New WebKit 归属按启动后新增 XPC 进程；生产 sentinel 0 变化）。

| 指标 | 历史 R3–Final Debug | R7 pre-final Debug | 目标 |
|---|---:|---:|---:|
| 冷启动 | 167.6 MB | 1199.7 ms（RSS 见下） | — |
| 应用页主进程峰值 RSS | 13.8 GB | **210.2 MiB** | ≤800 MiB |
| 应用页主进程稳态 RSS | 1–4 GB | **183.5 MiB**（结束 183.9） | ≤400 MiB |
| 新 WebKit 峰值合计 | 未归属 | **391.0 MiB** | ≤600 MiB |
| 主进程+新 WebKit 峰值 | 未归属 | **601.2 MiB** | 披露归属 |
| 缓存命中刷新 | 8368.5 ms | **[521.1, 496.5, 514.5] ms**（中位 514.5） | ≤1000 ms（脚本最终断言） |
| 10 次页面往返 | — | 无持续增长（结束 183.9，中段≈峰值尾部） | 无持续增长 |
| 退出资源释放 | — | 进程与新增 WebKit 全部退出 | PASS |

说明：
- 该次运行的 `apps_initial_ms=7570.5ms` 包含测试脚本导航固定 sleep（约 4s）的旧测量方式；脚本随后已改为在最后一次“软件卸载”点击前开始计时，但最终候选 GUI 因锁屏未重跑，**不宣称最终基础发现时间通过 ≤5s**（见 25-known-limitations）。
- `mdls` TTL 与审计后 `dupes coverage` 等改动在最终候选自动化测试覆盖，但未重新测量应用页。
- 13GB 根因已消除；Release 未重新测量（最终 Release 应用已构建，GUI 被锁屏阻塞）。

## 4. 回归防护

- 后端 88pt 缩略图 + 串行 >256 缓存 + 5s mdls TTL 固定在同文件；
- 前端 LRU 256 在 `AppsPage.tsx`；
- `s_r7_memory.py` 最终断言：主进程峰值 ≤800 MiB、稳态/结束 ≤400 MiB、新 WebKit ≤600 MiB、无持续增长（≤60 MiB）、空闲 ≤200 MiB、基础发现 ≤5s、缓存刷新中位 ≤1s、退出进程/WebKit 释放、生产 sentinel 0 变化；
- 该脚本在 pre-final Debug 通过旧版 13 项检查；新增断言与最终候选未执行（锁屏）。
