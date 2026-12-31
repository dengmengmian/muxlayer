# 04 第三方许可证评审

原则：本轮**没有引入任何第三方清理引擎代码**；外部项目只用于源码阅读与算法对照。下表区分“可借鉴思想/接口”与“可直接复制源码”的许可证边界。

| 项目 | 版本 / Commit | 许可证 | 复制源码进入本项目 | 作为运行时依赖 | 可独立重实现的点 |
|---|---|---|---|---|---|
| 2DriveScan | `main` tarball，2026-12-31 下载；CHANGELOG 0.6.0 (2026-12-11)；远端 API 不可达，未固定 SHA | MIT | 允许（保留版权与许可声明） | 可行但需评估维护/许可证清单；不必要 | `getattrlistbulk` 属性解析、rayon 目录并行、前/中/尾哈希、目录 mtime 复用（须补足失效风险） |
| dua-cli | `7d6341390da970f56225d659dbfbe1be66598f10` (2026-12-14) | MIT | 允许（保留声明） | 可评估 `dua-lib` 的 `Walk`/`MultiWalk`；当前不建议直接耦合 UI 进度模型 | `getattrlistbulk` 批量属性、8 字节对齐缓冲、APFS `ATTR_CMNEXT_CLONEID/EXT_FLAGS` 克隆识别、crossbeam 有界遍历、Windows `FileIdBothDirectoryInfo` |
| Mole | `ab35465be79fcd22e938b1552aa8f8d943d9dae5` (2026-12-31) | GPL-3.0 | **禁止**复制进闭源/非 GPL 产品 | 禁止（GPL 运行时耦合） | 安全模型思路：活跃进程/项目保护、Git 状态与手工修改保护、shell 清理脚本的 `# SAFE` 审计注释、测试夹具；需独立实现 |
| Czkawka | `08fe47e9b16aaad5f4c77125a4b926f10688830c` (2026-12-30) | MIT（图标除外，CC BY 4.0） | 允许（保留 MIT；勿复制图标） | 可作为参考/依赖评估 | prehash + full hash 缓存、按 size+mtime 失效、硬链接 inode 过滤、硬链接替代删除策略、进度/停止标志 |
| Pearcleaner | `7724df7111bff82ae243301cf701992ef05ecf19` (2026-06-22) | Apache-2.0 + Commons Clause（禁止售卖） | **禁止**复制（Commons Clause 非 OSI 许可，商业产品不可用） | 禁止 | 归属匹配维度清单（bundle id、team id、entitlements、容器元数据、launchd 程序路径、版本后缀剥离）；必须独立实现且加强共享保护 |
| WinDirStat | `e7ab3ba7a3e8285abf054610e02113606b4bf5f0` (2026-12-27) | GPL-3.0-or-later | **禁止**复制 | 禁止 | Windows 枚举策略：`NtQueryDirectoryFile` FileIdFullDirectoryInformation 解耦（与 `FileIdBothDirectoryInfo` 二选一）、reparse tag 解析、WOF/压缩/稀疏补查、`GetCompressedFileSize` 兜底、MFT 直接读取的可行性边界 |
| Bulk Crap Uninstaller | `30da609384c98ba6e35c6530129541ea4ff3970a` (2026-09-08) | Apache-2.0 | 允许（保留 NOTICE/许可） | 仅为 .NET/Windows 桌面组件，MuxLayer 不直接嵌入 | 多来源工厂（Registry 32/64、MSI、Store/AppX、Steam、Chocolatey、Scoop、Directory、Windows Feature）、置信度评分式残留、卸载前后快照比对、MsiExec 专用路径 |
| BleachBit | `21b08f1db3732d4cb96959bf0a4be96bdfd9aa27` (2026-12-29) | GPL-3.0（cleaner XML 标注 GPL-3.0-or-later） | **禁止**复制规则 XML/代码进闭源产品 | 禁止 | 声明式 cleaner 结构（`<var>/<option>/<action command search path os>`）、保护路径清单独立校验、preview 与 clean 走同一 command 生成器、cookie 保留清单 |

## 结论

- 可直接借鉴源码的项目：MIT 系列的 dua / 2DriveScan / Czkawka（保留许可证声明；更建议独立实现核心算法以免维护耦合）。
- GPL 项目（Mole、WinDirStat、BleachBit）与 Commons Clause 项目（Pearcleaner）：**只做行为与风险模式研究，不复制代码/规则文件**。
- Apache-2.0 的 BCU 可借鉴，但其目录/注册表启发式本身存在误判风险（见 17/18），不应原样照搬。
- 依赖新增建议：不引入第三方清理引擎；已有 `walkdir/libc/rustix` 足够做平台原生枚举 PoC；若引入 `rayon`/`crossbeam` 等通用并发库，走仓库依赖审批与 `deny.toml` 检查。禁止引入未审计的远程规则或脚本执行器。
