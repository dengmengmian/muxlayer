# 19 重复文件引擎审计

## 1. 当前实现（`dupes.rs`）

1. 枚举候选（`enumerate_candidates`，`dupes.rs:962`）：手写栈 + `read_dir` + 每项 `symlink_metadata`；跳过隐藏目录（`.` 开头）、build/依赖目录（`node_modules/.git/target/.venv/.next/.pnpm-store/...`）、package 目录、`~/Library`、`~/Library/Mobile Documents`、`CloudStorage`、`.Trash`、数据库/VM 扩展名、`docker.raw`、云占位符、保护/排除项、跨设备；≥min_size（默认 4 MiB，前端设置可调）的文件入候选；`nlink>1` 文件**不进入候选**，单独放入 `hardlinks` 映射；`max_candidates=500,000` 截断标记。
2. Stage 1 按精确大小分组（`dupes.rs:631`）。
3. Stage 2 快速指纹（`quick_fingerprint_inner`，`dupes.rs:350`）：读取头/中/尾采样计算 SHA-256？使用 `sha2`；同一 size 组内分组。
4. Stage 3 全文件流式 SHA-256（`dupes.rs:680`），前后校验文件身份（打开时 `O_NOFOLLOW`/身份检查、读后复查）。
5. Stage 4 同组逐字节流式比较（`dupes.rs:723`，1 MiB 缓冲，以代表副本为基准），确认内容一致；每组至少保留一份（前端/计划约束）。
6. 结果：`duplicate_file_count` 统计所有组内副本数；`reclaimable_estimated_bytes` = 各组总分配字节 − 保留副本分配字节；无持久化哈希缓存；`clone_uncertain=true`；硬链接另列 `hardlink_groups` 并标注“不释放空间”。
7. 无并行：枚举/哈希/比较均在调用线程串行（无 rayon/线程池）。

## 2. 隔离夹具验证（`/private/tmp/muxlayer-r9-fixtures/dupes`，min_size=1）

夹具内容：1 MiB 相同内容 `a.bin/b.bin`（`a` 与 `a-hardlink` 硬链接）、1 MiB 首字节不同 `c.bin`、1 MiB 中位字节不同 `d/e.bin`、同名不同目录 `x1/same.dat`/`x2/same.dat`、8 MiB `bigA.bin` 与 `cp -c` 克隆 `bigClone.bin`、16 MiB 稀疏 `sp1/sp2`。

| 场景 | 结果 | 判定 |
|---|---|---|
| 完全相同 + 硬链接 | 硬链接被单独列为 1 个 hardlink group（2 路径，1 MiB，提示不释放空间）；`a.bin`、`a-hardlink.bin` **都未进入重复候选**；相同内容的 `b.bin`/`d.bin`/`x1/same.dat` 成为 3 副本组（reclaim=2 MiB） | **缺陷**：硬链接文件的内容副本被丢弃（见下） |
| 仅硬链接(A+A2) 与独立副本 B 内容相同 | 独立夹具：`groups=0, duplicateFileCount=0, candidates=1, hardlinkGroups=1` | **确认漏报**：A/A2 与 B 完全相同却不报告重复；应把每个 inode 取一个代表参与分组，同时标记其硬链接关系 |
| 同大小不同内容（首字节） | `c.bin` 与 `x2/same.dat`（内容相同）成组；不与 `a/b` 组混 | 正确（全量 SHA-256） |
| 头尾同、中间不同（d/e） | `e.bin` 未进入任何组 | 正确（Stage 3/4 拦截） |
| 同名不同目录不同内容 | 跨目录同名不误报（按内容分组） | 正确 |
| APFS clone pair（bigA/bigClone） | 成组，2 副本，totalAlloc 16 MiB，**reclaim_estimated=8 MiB**，`clone_uncertain=true` | **计量缺陷**：实际删除其一释放 0 物理块；估算高估 8 MiB（与 14 号 clone 实验一致） |
| 稀疏对（16 MiB zeros） | 成组，每副本 allocated=0，reclaim=0 | 正确 |
| 删除后文件变化/保留副本消失 | 代码有 `verify_duplicate_copy`/`verify_duplicate_keep`/`open_verified` 身份复核（`dupes.rs:305-580`）；单元测试 `r5_dupes_test` 通过；本轮未构造真实执行删除（见 16 安全约束） | 设计正确；需补执行时夹具 E2E |
| 读失败/无权限 | `ReadErr::Changed/Unreadable` 计入 `unconfirmed`，不把不确定当重复；错误计数分类 | 正确（保守） |

真实目录：`~/Develop/app` min 4 MiB 直接扫描 6.03 s（18,148 目录、217,654 文件、236,498 metadata lookup、168 候选、4 组 9 文件、可回收估算 26.47 MB、读取哈希 65.1 MB）；`cloneUncertain=true`。snapshot 复用路径下（≥256 KiB 记录）可省枚举，但 hash 仍需读取内容，无缓存。

## 3. 与 Czkawka / 2DriveScan 对比

| 维度 | MuxLayer | Czkawka | 2DriveScan |
|---|---|---|---|
| 分组阶段 | size → 采样 → SHA-256 → 逐字节确认 | size/name → prehash（首尾）→ full hash（BLAKE3/XXH3 可选）；可选 name 分组 | size → 首尾 16 KiB XXH3 → 全量 XXH3-128 |
| 哈希缓存 | 无 | 有（prehash/full 缓存，按 size+mtime 校验） | 无（仅扫描树缓存） |
| 并行 | 无（串行） | rayon 并行 | rayon 并行 |
| 硬链接 | 多链接文件完全排除出候选 → 会漏报 | dev/ino 去重，保留一个代表参与分组 | 同 inode 只计一次并排除重复 |
| APFS clone | 未检测，估算高估 | 未检测 clone（仅硬链接） | 未检测 clone |
| 删除方式 | 隔离区/保留副本约束 | 删除/Trash/硬链接替换 | 移到 Trash/直接（UI 约束） |
| 缓存失效风险 | 无缓存 | size+mtime 不校验内容/ctime/ino（同 mtime 篡改会陈旧） | 目录 mtime 增量同风险 |
| 大文件内存 | 1 MiB 缓冲流式 | 2 MiB/线程流式 | 16 KiB 边缘 + 流式 |

## 4. 结论与建议

1. **修复硬链接候选排除**：对 `nlink>1` 的 inode 选一个代表路径参与 size/hash 分组（其余路径只作为该代表的别名展示）；同一 inode 不作为“重复副本”计数；这样既不误报也不漏报。
2. **clone 检测/释放语义**：macOS 原生枚举顺带取 clone id（或对候选另用 `getattrlist`），同 clone id 组标记共享；`reclaimable_estimated_bytes` 对 clone 组降级为 0/估算区间并 UI 明示。
3. **并行 + 缓存**：按 size 组并行哈希（CPU/IO 有界）；持久化缓存键含 `dev,ino,size,mtime_ns,ctime_ms,hash_algo,hash_version`（不只 size+mtime）；文件变化时失效；缓存只作预筛，最终仍按内容确认。
4. **性能目标**：真实开发目录 217k 文件 6 s，主要是目录枚举与 lstat（236k 次）+ 少量哈希；接入统一 inventory 后可从共享清单直接取候选（≥256 KiB 已记录），省掉重复枚举；哈希阶段并行后可把大组吞吐提升 2–4×（需 benchmark 验证）。
5. **选择/保留语义**：已实现每组至少保留一份且验证保留副本；需补“跨组/跨页选择”与“保留副本被删除后阻断”执行时 E2E（现有测试覆盖部分，本轮未做真实执行）。
