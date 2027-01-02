# 许可证兼容矩阵

| 项目 | 代码许可证 | 数据/图标/测试许可证 | 允许借鉴方式 | 对 MuxLayer（UNLICENSED 私有）的引入结论 |
|---|---|---|---|---|
| 2DriveScan | MIT | 仓库内 LICENSE 为 MIT | 可借鉴算法/结构，需保留版权声明再复用 | 仅独立实现，不复制代码 |
| dua-cli | MIT | crate license MIT | 同上 | 不引入整库，仅算法/边界参考 |
| ncdu | MIT（`LICENSES/MIT.txt`） | 无额外限制声明 | 可借鉴格式思想与实验结果 | 不引入源码，独立实现紧凑 schema |
| WinDirStat | GPL-3.0（`LICENSE.md`） | 同上 | 仅研究公开行为/算法，不得复制实现 | 拒绝复制；独立实现行为语义 |
| Czkawka | MIT（`LICENSE_MIT_EVERYTHING_OUTSIDE_ANY_CARGO_APP_LIBRARY`） | 图标 CC-BY-4.0；测试文件 CC-BY-4；`tool_crates/file_fixer` 为 MIT/Apache-2.0 | 可借鉴分组/缓存机制 | 独立实现指纹缓存与分组，不复制图标/测试资产 |
| Watchman | MIT | 无额外限制 | 可借鉴事件/游标模型 | 不引入服务/代码 |
| Salsa | MIT OR Apache-2.0 | 同上 | 可借鉴算法思想；引用需按任一许可证声明 | 不引入框架，仅自研轻量依赖映射 |
| diskonaut | MIT | 同仓库 MIT | 可借鉴流式 UI 通信模式 | 独立实现 |
| Syncthing | MPL-2.0 | 无额外 | MPL 文件级 copyleft，复制源码需同文件许可 | 不复制源码，只借鉴边界用例 |
| BleachBit | GPL-3.0（`COPYING`） | 规则/文档可能独立分发（仓库内以 GPL 为主） | 仅研究规则结构/安全边界，不得复制实现或规则库 | 拒绝复制；Batch B 独立规则表 |

结论：本轮没有引入任何外部仓库源码、数据或依赖；所有采用机制均为独立实现。
