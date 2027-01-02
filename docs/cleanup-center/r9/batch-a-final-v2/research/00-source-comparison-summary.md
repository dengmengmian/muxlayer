# A3.0 开源源码级对照研究汇总

所有仓库均克隆到隔离目录 `/private/tmp/muxlayer-r9-a3-src/`，只读阅读源码/测试/许可证，未构建或运行第三方脚本。详细对账见 01–10，许可证矩阵见 11，架构决策见 12，基准对照见 13。

| 项目 | 固定 Commit | 版本日期 | 许可证 | 主要可借鉴机制 | 对 MuxLayer 的最终决策 |
|---|---|---|---|---|---|
| 2DriveScan | `7ec73183114978cbe88bb08e7de41d52605f1d09` | 2026-12-29 | MIT | 原生批量枚举、隐藏/未归属空间展示、目录 mtime 复用思路 | 借鉴未归属空间显式字段；拒绝 mtime-only 复用与无身份计数 |
| dua-cli | `7d6341390da970f56225d659dbfbe1be66598f10` | 2026-12-14 | MIT | 后台遍历、Arena/树聚合、快照流式 diff、取消传播 | 借鉴快照差分/聚合思路；不替换现有 inventory/磁盘安全链 |
| ncdu | `1b3d0a670e730b338de6b716e2a60cf86351e44b` | 2025-10-24 | MIT | 变长记录、压缩块、块索引、有界解压缓存、按需目录浏览 | 作为紧凑存储实验依据；MuxLayer 采用 SQLite 紧凑 schema（见 10/11 与 index 实验） |
| WinDirStat | `ed4d96b6788a48e8fc9f2fe252323cda91672ba7` | 2027-01-01 | GPL-3.0 | 子树刷新、祖先更新、逻辑/物理空间区分、重解析点分类 | 只借鉴公开行为与刷新/空间语义；拒绝管理员/MFT 依赖 |
| Czkawka | `a228f11891cd8c1332baf1185cc8aca108f2a2e9` | 2026-12-31 | MIT（图标 CC-BY-4.0） | 大小分组→采样→完整哈希、缓存、取消 | 等价机制落地为独立实现：持久 ContentFingerprint+身份/ctime/算法版本校验，执行前复核 |
| Watchman | `6f616d265681f734c8c333550bbab2f5bfcff595` | 2026-12-31 | MIT | 变化时钟/游标、fresh instance、事件合并、连续性丢失 | 保留 FSEvents 提示 + 索引对照模型，不引入常驻服务 |
| Salsa | `18f1f7c12bd9f9b87f19abc02958943ada377d1e` | 2027-01-01 | MIT OR Apache-2.0 | revisions、changed_at/verified_at、Red-Green/backdating | 不引入完整框架；采用显式依赖映射 + 变更集作用域 + 输出指纹复用 |
| diskonaut | `65cd829069e275dc8a3e4493d0da7f8f08055d82` | 2022-02-19 | MIT | 扫描中实时浏览/聚合、扫描线程与 UI 通信 | 采用有界流式预览（ProvisionialPreview）+ 轮询状态，不阻塞索引线程 |
| Syncthing | `3a9117906a96aafe46cb4d165399efbedfc7b6bc` | 2027-01-01 | MPL-2.0 | watch aggregator 去抖、范围合并、目录/文件事件边界 | 仅借鉴边界用例与去抖语义，保持直接子目录刷新与保守全量回退 |
| BleachBit | `1c4ff2ac25cb3ad7b75d90e0fd834189c0d4ae0d` | 2027-01-01 | GPL-3.0 | 声明式规则、平台条件、Protected Paths、预览一致性 | 仅借鉴声明式规则/保护语义，Batch B 实现独立；拒绝其弱保护与隐式顺序 |

> 说明：2drivescan 完整 SHA 为 `7ec73183114978cbe88bb08e7de41d52605f1d09`。研究结论只影响设计，不复制受限制实现。
