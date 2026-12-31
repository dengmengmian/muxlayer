# 14 空间计量审计与真实对账

## 1. 当前计量口径（源码）

| 模块 | 分配空间口径 | 硬链接 | 符号链接 | 克隆/稀疏/压缩 | 备注 |
|---|---|---|---|---|---|
| `accounting.rs` | `st_blocks * 512` | 全局按 `(dev, ino)` 去重，只有 nlink>1 才查表；重复项不计 files/logical/alloc | 计 `symlinks`，0 字节 | 稀疏由 blocks 正确反映；APFS clone 无法区分；无压缩（macOS 透明压缩无） | `stat_file` 单文件单文件也去重（视作首次） |
| `disk.rs` | `meta.blocks()*512`（`fsmeta::MetaExt`） | 全局 `seen_inodes` HashSet（仅 nlink>1 插入） | 0 字节 | 同 accounting；无 clone；云占位只标记 | `/Users` 与 `du` 误差 0.18%（见下） |
| `scan.rs::size_project` | 同上，但 `seen_inodes` **每个项目独立** | 项目内去重，跨项目不共享 | 跳过 | 无 clone | 项目 build/deps/source 分类按第一层目录名 |
| `tree_unix.rs::TreeSnapshot` | `blocks*512`，含符号链接自身 blocks | 文件 nlink>1 计入 `shared_hardlink_bytes` 不计 reclaimable | 计入 allocated，但不计入 reclaimable/shared（若 symlink 有 blocks 时 `allocated != reclaimable+shared`） | 无 clone | 目录树快照逐项保存 dev/ino/size/mtime/nlink/blocks |
| `dupes.rs` | 每组 `total_allocated_bytes`、`reclaimable_estimated_bytes = total_allocated - keep_copy_allocated` | 硬链接文件**完全跳过候选**（见 19 缺陷） | 跳过 | 稀疏 0 分配正确；clone 每份都算分配，估算偏高 | `clone_uncertain=true` |
| `large.rs` | `size_bytes = sf.allocated`，`logical_bytes = sf.size` | 展示时按 (dev,ino) 去重 | 跳过 | 无 clone | 字段命名易误读（size_bytes 实为分配字节） |
| `platform.rs` Windows | `blocks = ceil(len/512)`，`dev=ino=0`，`nlink=1` | 完全失效（无法去重） | — | 与 NTFS 分配/压缩/稀疏完全不同 | 未编译通过（15 错误） |

## 2. 历史 361.81 GiB / 97.23 GiB 解释（问题 E）

**结论：两个数字不是同一口径，不能直接相减；它们的差额 264.58 GiB 已在 R2.1 历史文档中被逐项分解，并非全部“漏扫”。**

- `buildBytes`（R2.1 次 361.81 GiB）：项目第一层名字命中 target/build/dist/out 等的头部目录分配字节（硬链接去重），**包含大量被安全证据阻塞、不可清理的合法构建产物**，且 profile 组件与 incremental 有重叠（文档记录 23.37 GiB，组件和 382.65 GiB > buildBytes 359.28 GiB）。
- `cleanableBytes`（97.23 GiB）：只计通过证据链且扣除共享硬链接的**可回收估算**；incremental 只计 `nlink<=1` 文件，profile bundle 需指纹哈希/硬链接/对象头证据全部通过。
- R2.1 原始分解（2026-12-29 快照）：264.58 GiB 中最大两项是 (1) CodeLeveler Cargo 1.90 debug deps 233.78 GiB 等因 `cua_driver_sdk` 未哈希与 Swift symlink 阻塞的 bundle；(2) src-tauri debug deps 约 33.5 GiB 新格式 stale CGU 无当前硬链接证据；其余为受保护根输出/统计目录/未知 incremental/非 Rust 内容/重复统计口径/元数据失败。详见 `docs/cleanup-center/r2-1/accounting.md` 第 3 节。
- 该历史数据今天已不存在（当前 HOME 全部项目仅 121.57 GiB，CodeLeveler 等数据已移除）；**无法重放历史快照**，本轮同一口径在真实 HOME 重新对账（12 号文档）：build 92.95 GiB、项目 cleanable 73.19 GiB，可精确拆成 Rust incremental 33.22 + Rust profile 36.10 + node_modules 3.87 + python 0.0001 GiB = 73.19 GiB；build 与 cleanable 的 23.62 GiB 差值来自受保护/未验证/名称命中目录等（含 Swift 0.72 GiB、Git 0.83 GiB 名称 build、非 Rust `build/` 等）。
- 历史文档中还有一条“Rust Profile 从 24.53 GiB 收紧到 2.75 GiB”的算法变化，说明 `buildBytes` 与 `cleanableBytes` 会随安全证据规则反向变化，不应作为“应该可以达到”的目标值。

## 3. 真实文件系统对照

### 3.1 受控夹具（`os_semantics`）

内容：`plain.bin` 8 KiB + 硬链接 `sub/plain-hardlink` + 符号链接 + 32 MiB 稀疏文件 + `cp -c` APFS clone 8 KiB。

| 工具/口径 | allocated | logical | files（去重后） | 说明 |
|---|---:|---:|---:|---|
| MuxLayer `accounting` | 16,384 | 33,570,816 | 3 | hardlinksDeduped=1, symlinks=1 |
| MuxLayer `disk-scan` | 16,384 | 33,570,816 | 3 | totalFiles=3, totalSymlinks=2?（夹具目录含 2 个 symlink） |
| 原生 PoC 四实现 | 16,384 | 33,570,816 | 3 | 完全一致 |
| `du -sk` | 16 KiB | — | — | 分配块口径一致 |
| `du -sk -A`（apparent） | — | ~32.02 MiB | — | 逻辑口径一致 |

**APFS clone 结论**：`plain.bin` 与 `plain-clone.bin` 各计 8 KiB（`st_blocks` 相同），总 16 KiB；实际物理共享 8 KiB。所有基于 `stat`/`du` 的工具都无法识别共享，MuxLayer 当前 `clone_uncertain=true` 仅作免责声明，没有量化。

### 3.2 真实目录

| 路径 | MuxLayer | 独立工具 | 差异 | 解释 |
|---|---|---|---|---|
| HOME（同时间窗） | 磁盘扫描 241,566,613,504 B | 原生 bulk-parallel 242,036,584,448 B；`du -sk` ≈ 241.99 GB | −0.18% vs PoC；−0.18% vs du | 非原子快照时间窗内系统写入、cloud/边界差异；口径一致 |
| 仓库 AgentGate | `accounting` 67,924,598,784 B | 原生 PoC 67,924,598,784 B | 0 | 含 target 91,368 个硬链接重复，均正确去重 |
| `/` 整盘 | 373,546,414,080 B（347.89 GiB） | `df` Data 卷 used 352,647,140 KiB ≈ 361.1 GB（十进制） | 不可直接比 | MuxLayer 根扫描含只读 `/System`（~46 GB）+ `/Applications`+`/private`+`/Users`，而 `df` 的 Data 卷 used 是 APFS 卷级统计，且无 APFS 快照/可清除空间口径；两者 scope 不同 |
| 磁盘物理容量 | 容器 494.4 GB，free 96 GB | — | — | 卷共享容器，不能把各 volume used 相加 |

## 4. 隔离区/恢复真实释放实验（`/private/tmp`，64 MiB 级）

使用 `bench-muxlayer quarantine-probe`：`capture_target` → `quarantine_move`（同卷 rename）→ `restore_quarantined` → 再次 capture/move → `purge_quarantined`。`df -k /private/tmp` 与 `volume_available_bytes` 同步观测。

| 对象 | 文件属性 | 捕获 allocated / logical | purge 报告 freed / shared | `available` 实际变化（restore→purge） | 结论 |
|---|---|---|---:|---:|---|
| `plain.bin` + 同 inode `plain.link` | 普通文件 nlink=2 | 67,108,864 / 67,108,864 | freed **0** / shared **67,108,864** | 0 | 正确：还有别的硬链接，删一个不释放空间 |
| `sparse128m.bin` | 稀疏（truncate 128 MiB，无写入） | 0 / 134,217,728 | 0 / 0 | 0 | 正确：按分配块计，逻辑大小不是释放量 |
| `cloneB.bin`（`cp -c` 自 plain.bin） | APFS clone，与 `plain.link` 共享块 | 67,108,864 / 67,108,864 | freed **67,108,864** / 0 | **0** | **缺陷**：实际释放 0（共享块仍在 plain.link），报告高估 64 MiB |
| `sub/`（3×2 MiB 文件 + 指向外部的符号链接） | 目录 | 6,291,456 / 6,291,456（files=4） | 6,291,456 / 0 | **6,291,456** | 正确；符号链接被 unlink 不跟随（目标在隔离夹具中仍存在） |
| 最后删除 `plain.link` | — | — | `df` used 下降 65,536 KiB = 64 MiB | — | 共享块直到最后一个引用消失才释放，验证 clone/hardlink 语义 |

隔离区移动本身不释放空间（rename 同卷），UI 文案也区分 `quarantinedBytes`（R8 修复）；但 `purge_quarantined` 对 clone 的 `freed_bytes` 仍按 `blocks*512`（`fileops_unix.rs:708-716`），在 APFS clone/快照/压缩场景会**高估实际释放**。Windows 上 `blocks` 公式更是把逻辑大小当分配大小。

## 5. 其他计量缺陷

1. `AssetCandidate.reclaimable_bytes` 对 `cleanable=false` 的资产仍非零（实测 Swift `.build` 770 MB cleanable=0 但 reclaimable=770 MB）。
2. `Project.protected_bytes = build_bytes - cleanable_bytes`（`scan.rs` 结尾）混淆 deps cleanable 与 build，和 totals.protected 不可解释；夹具中 `node_tracked_modules` 等项目出现 cleanable 包含 deps 的情况。
3. 多模块/多对象简单相加会重复：Rust incremental 与 profile 共享硬链接（当前 HOME rust_build shared 43.92 GB），`large`/`dupes` 不进入推荐；必须继续使用“可回收估算 = 分配 − 共享硬链接 − 保留副本”并禁止把 allocated 当 freed。
4. `disk-scan` 的 `unknown_unattributed_bytes` 仅在 `scope_kind=="entireMac"` 计算且本轮 JSON 未返回（`coverage.unknown_unattributed_bytes=None`），无法给出“已用但未被扫描归属”的可信数字；此外该计算用 volume used − 扫描总量，跨只读 `/System`/Data 卷时口径本身有歧义。
5. 无 APFS purgeable / 本地快照 / Time Machine / 保留空间 / 云占位空间口径；Windows 无 Cluster/压缩/稀疏/ADS/Reparse/VSS 口径（见 15）。
6. 结论回答“统计准不准”：对 `st_blocks*512` + 硬链接去重口径，macOS 上**与 du 基本准确（0.18% 差异，时间窗/并发导致）**；对“物理唯一空间/实际释放空间”，**不准确**（clone、共享块、系统 purgeable/快照、quarantine 报告高估）；对 Windows 完全错误。
