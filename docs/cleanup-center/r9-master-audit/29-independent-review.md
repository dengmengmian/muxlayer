# 29 独立复审（局限、冲突与未验证项）

> 说明：本轮由单一执行者在同一会话完成，没有第三位独立审计员；以下为“独立复审式自查”与可复验证据清单，不冒充外部独立审计。

## 1. 交叉验证与发现的自相矛盾

| 检查 | 结果 |
|---|---|
| PoC 实现互相对账 | 四实现一致；但与 `accounting` 对照时发现 PoC 初版硬链接去重条件写反（重复簇数被当重复数），已修复并用 `find|stat|uniq` 与 `accounting` 复核。说明**必须有独立口径对照**，否则“自己和自己一致”无意义 |
| MuxLayer vs 系统工具 | HOME 扫描 241.57 GB vs PoC 242.04 GB vs `du -sk` 241.99 GB；误差 0.18% 由此确认口径一致而非猜测 |
| 隔离释放实验 | clone 报 freed 64 MiB 但 `df`/statvfs 实际变化 0；硬链接报 0/共享 64 MiB 且最后引用删除时 `df` 释放 64 MiB；与代码语义一致 |
| 历史数据冲突 | 用户/历史文档 361.81/97.23 GiB 与当前实测 92.95/73.19 GiB 差异来自 (a) 时间点数据已变（CodeLeveler 302 GiB target 不存在于当前环境；HOME 项目总 121.57 GiB），(b) 口径不同，(c) 规则收紧。已用 R2.1 文档解释历史，未把差额当“漏扫” |
| R8 文档归因纠正 | R8 `07-test-results.md` 将 `scan_rust_test` 整体列为 1.94/1.95 环境缺失；本轮复现证明 `workspace_custom_dirs_shared_target_and_nested_projects` 是 Cargo 1.98 split build-dir 的真缺陷（`.cargo-build-lock` 未识别） |
| Windows 结论边界 | 只声称编译失败/接口调研/交叉编译；明确无真机运行、NATIVE_RUNTIME BLOCKED，未用交叉编译冒充通过 |
| 许可证 | 实际读取仓库 LICENSE/COPYING 文件（而非 README 推断）；GPL/Commons Clause 明确禁止复制 |

## 2. 未验证/无法验证（必须保留标记）

| 项 | 状态 | 原因 |
|---|---|---|
| Windows 真机扫描/基准/USN/ReFS/exFAT/长路径/权限 | NOT_EXECUTED / BLOCKED | 无 Windows 主机/VM/runner |
| Windows 产品执行链（隔离/恢复/删除） | 不存在且不可编译 | 仅 stub；本轮未实现 |
| 商业产品官方资料 | 网络抓取失败 | 仅列公开定位，未用于算法结论 |
| 2DriveScan 精确 commit SHA | 未固定 | GitHub API/网络失败，使用 main tarball（CHANGELOG 0.6.0） |
| Mole windows 分支成熟度 | 未审计 | 克隆 windows 分支网络失败；仅确认主分支无 Windows 清理代码 |
| 2DriveScan/czkawka/dua/WinDirStat/BCU 实际运行性能 | NOT_EXECUTED | 本轮仅源码阅读 + 自写 PoC；避免引入/运行未审计清理工具；2DriveScan 性能声明以自写同类 PoC 实测作合理性对照，不当作其官方实测 |
| 真实 HOME 冷缓存/重启后性能 | 未执行 | 禁止清缓存/重启改系统状态；均为近似热缓存 |
| 真实 Desktop UI 帧级性能/IPC 时延 | NOT_MEASURED | 仅后端 release harness 与 R8 文档的历史记录 |
| 真实用户清理/卸载/恢复 | 未执行（合规） | 仅在 `/private/tmp` 隔离夹具做移动/恢复/清除实验；未删除真实用户文件、未卸载真实应用 |
| 本机 1.94/1.95 工具链相关 Rust 测试 | 环境缺失 | 本机仅 1.90/1.98/stable；无法复验完整能力表 |
| sccache/CARGO_INCREMENTAL/pnpm 相关测试 | 环境失败（16 项） | 已逐条给 panic 根因；非产品结论 |
| 前端 1138 单测/tsc/eslint/prettier | 未在本轮重跑 | R8 已有记录；本轮未改前端代码；不宣称本轮复核 |
| Windows `acceptance.ps1`/PoC 运行 | 未执行 | 同 Windows 环境缺失 |
| APFS 压缩/purgeable/Time Machine 快照真实样本 | 未测 | 当前无本地快照；压缩样本未构造 |
| NTFS AllocationSize/压缩/稀疏真机值 | 未测 | 无 Windows；依据官方 API 语义设计 |
| 12 号文档中 Rust profile/Swift 阻塞的具体原因 | 部分推断 | Swift `.build` cleanable=0 的精确 reason 未从详情导出（`assetKinds.reasonSamples` 未采集）；已标为需复核 |

## 3. 仍需用户/团队决策的问题

1. 全盘扫描范围：是继续把 `/System` 等只读参考区纳入“整个 Mac”，还是改成“用户可清理范围 + 独立系统容量对账”？（建议后者）
2. 历史 KPI 是否废掉 `buildBytes` 口径，改由规则/证据输出分类指标？（建议是）
3. Windows 真机环境来源（自有机器/CI runner/VM）与时间表；在真机通过前是否接受“Windows 功能在产品中隐藏”的临时策略？
4. 官方卸载器执行的授权级别与白名单策略（尤其在 Windows 上运行第三方卸载器）。
5. 持久索引的隐私边界（是否索引全量文件名及是否允许清除/加密；当前索引未实现，必须先定边界）。
6. 规则覆盖优先级：Java/Android、容器、AI 工具、国内常用软件、Windows 开发栈的排序及是否引入声明式规则外部文件。

## 4. 证据可复验清单

- 脚本/PoC：`scripts/cleanup-engine-audit/`（`make_fixtures.py`、`make_false_positive_fixtures.py`、`macos-native-scanner/`、`windows-native-scanner/`、`bench-muxlayer/`、`run_real_benchmarks.sh`、`windows/acceptance.ps1`）。
- 原始结果（本地不提交）：`/private/tmp/muxlayer-r9-results/`（devscan/smart/apps/dupes/large/disk/native/quarantine/false-positive/cargo-test logs）。
- 可提交文档：本目录 00–30 与合并版 `R9-MASTER-AUDIT-CONSOLIDATED.md`。
- 基准复跑：按 `scripts/cleanup-engine-audit/README.md`；任何结论应在同一环境下复跑并对比 JSON。
