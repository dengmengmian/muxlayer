# 磁盘占用与释放量统计（Disk Accounting）

> 证据基础：`validation/feasibility-results.md` V3（APFS 实测）、V2（Cargo 目录）、`research/agentdisk.md`（硬链接口径实现）、`research/cargo-sweep.md`（货架账问题教训）。所有口径均为 `SOURCE_VERIFIED`/`RUNTIME_VERIFIED`，未验证处标 `UNKNOWN`。

## 1. 第一性原理

清理工具展示的数字必须回答用户真实的问题：**「点这个按钮，我实际能多出多少可用空间？」** 而不是「这些文件加起来看起来多大」。因此：

- 从不把「逻辑大小」当「可释放空间」；
- 从不把「移入隔离区/废纸篓」当「已释放」；
- 无法精确知道时展示估算并标注原因，不假装精确；
- 同一物理数据只计一次（或明确说明不可判定）。

## 2. 七种口径定义

| 口径 | 定义 | 数据来源 | 用途 |
| --- | --- | --- | --- |
| 1. Logical Size 逻辑大小 | 所有条目 `st_size` 之和（目录为其下文件之和） | `lstat` | 树视图/文件大小排序；**不用于**「可释放」主数字 |
| 2. Allocated Size 分配大小 | `st_blocks * 512` 之和（APFS/FAT 等 st_blocks 单位 512B；sparse/clone/硬链接各按其规则） | `lstat` | 单文件「磁盘占用」列 |
| 3. Unique Allocated Size 去重分配大小 | 对选中集合内文件按 `(st_dev, st_ino)` 去重后累加 `st_blocks*512`，目录/symlink 计 0；父目录与子路径重叠时只保留最顶层项 | 扫描时记录 dev/ino/nlink/blocks | 清理预估的基准 |
| 4. Estimated Reclaimable Size 可释放估算 | 去重分配大小中，只计入「删除后确定/大概率会归还卷空间」的部分：`nlink==1` 的普通文件计入；`nlink>1` 仅当该 inode 的全部 nlink 个链接都在选区内才计入，否则计 0 并标 `shared_hardlink`；symlink 0；sparse 按 blocks；APFS clone 无法检测共享 → 标 `apfs_clone_uncertain` 并以「估算」展示 | 规则 + inode 信息；同卷文件计数；`statfs` 仅用于交叉核对 | 展示「预计可释放」，永远带「估算」语义（若含 clone 不确定项给出提示） |
| 5. Selected Cleanup Size 选中清理大小 | 当前勾选条目按口径 4 计算；不重复计父子重叠（父被选中则子项自动合并展示） | 实时派生 | 确认弹窗与底部栏数字 |
| 6. Quarantined Size 隔离占用 | 已移入隔离区、尚未彻底删除的数据量（含硬链接语义：移动只是 rename，原卷空间不释放；跨卷复制时源卷释放、目标卷新增，需分开显示） | 隔离日志 entry.bytes（清理前实测）+ 当前隔离区实测 | 隔离区页面与结果页：**明确不计入「已释放」** |
| 7. Actually Freed Size 实际释放 | 对「永久删除」成功的条目，按口径 3/4 逐项累计（去重、硬链接全部在计划内才计），并与同卷 `statvfs` 的 `f_bavail` 变化交叉记录；两者不一致时分别展示（`freed_by_items`、`volume_delta`），不强行取最大值 | 删除前快照 + 删除后复测 `statfs`；逐项结果 | 结果页主数字 `实际释放`；若卷变化被其他进程影响，注明「卷可用空间前后差：X（可能受其他进程影响）」 |

> 口径 4 的诚实边界：**仅靠 `stat` / `du` 无法判定 APFS clone 共享**（V3 实测 clone 后两文件各自 `st_blocks` 均 64MiB、`du` 重复计、`df` 不变）。补充证据（`SOURCE_VERIFIED`，非 R0 实测）：Mole 的 `cmd/analyze/clone_darwin.go:19-55` 用 macOS `getattrlist()` 的扩展属性 `ATTR_CMNEXT_CLONEID (0x100)` + `ATTR_CMNEXT_EXT_FLAGS (0x200)` / `EF_SHARES_ALL_BLOCKS (0x40)` 读取 clone id 与「是否共享全部块」，并在 `read_dir_darwin.go:159` 按 `(dev, clone_id)` 去重、`scanner.go:1436` 对 sharesAllBlocks 的单文件去重。这说明 macOS 存在可用的 clone 识别手段，但：(a) 粒度有限（只保证「完全共享」的 clone 可判；部分改写后 shares=false 但可能仍共享部分块）；(b) R0 未在本机实际调用验证该 syscall，且它需要 `unsafe` FFI（根 workspace `unsafe_code = "forbid"`）；(c) 本地快照仍无法从用户态枚举。因此：**R1 先按 `st_blocks`/inode 估算并对 APFS 附注「克隆/快照共享未知」；R2 起在 macOS 平台适配层实现 `getattrlist` clone-id 去重（与 `stat` 结果交叉，`sharesAllBlocks` 才去重，失败回退估算）并补独立实测**。估算结果始终附注「APFS 克隆/快照共享空间可能使实际释放小于估算」。

## 3. 逐项文件系统情形

| 情形 | 处理方式（必须做的） | 展示（必须说的） | 证据/状态 |
| --- | --- | --- | --- |
| 普通文件 | `alloc = st_blocks*512`，nlink==1 计入可释放 | 分配大小 | V3 |
| APFS Clone（同卷复制/`cp -c`/APFS 自动放弃） | R1：不去重（`stat` 无信息），删除其一可能释放 0；R2：macOS `getattrlist` clone-id（仅 `EF_SHARES_ALL_BLOCKS` 完全共享才去重，失败回退） | 「APFS 克隆共享未知/已按 clone-id 去重；实际释放以卷可用空间为准」 | V3 实测 stat 不可见；Mole `clone_darwin.go:19-55` 源码证据；R0 未实测 getattrlist |
| Hardlink（pnpm store、Cargo 硬链、用户 `ln`） | 选区内按 `(dev,ino)` 去重；`nlink>1` 且无法确认所有链接都在选区内 → 可释放计 0 并标 `shared_hardlink`；若计划覆盖了该 inode 的全部链接（扫描全集内计数 == nlink）才计入 | 详情显示「存在 N 个硬链接，预计释放 0（仍有其他位置引用）」 | V3；`agentdisk size.rs` 单树去重可参考，但无跨树 inode 表 |
| Sparse 文件 | 逻辑大小与分配大小分列；可释放按分配大小 | 示例：`逻辑 1 GB / 占用 0 B` | V3 |
| Symlink | 不跟随（`lstat`）；不计可释放；扫描永不进入链接目标；删除 symlink 本身只删链接 | 「符号链接（不跟随）」 | V3 |
| 同一目录被多条规则命中 | 规则引擎按「先匹配者拥有」归属，同一路径只产生一个 Item（rule_id 合并记录） | 不重复展示 | 设计约束，`rule-engine.md` |
| 父子目录重叠（Worktree 内含 `target/`、`node_modules/` 嵌套） | 计划构建时压缩为最小顶层项；子项归属父项 `children`，父项被勾选时子项不再单独计数。开发清理中若用户只选子项（如只清 `target/debug/incremental`）则保留父级其他部分 | 父项展开可见子项，金额不叠加 | 设计约束 |
| Worktree 多份 `node_modules`/`target` | 每个 Worktree 单独计；共享 hardlink 按上两行处理；**不按项目名合并** | 项目详情分 Worktree 列 | 设计约束 |
| pnpm Store | `node_modules/.pnpm` 内多为硬链接到 `~/.pnpm-store`/`~/Library/pnpm/store`（store 位置因版本/配置而异，`UNKNOWN` 具体默认路径以实测为准）；清理 `node_modules` 若 store 仍引用则可能释放 0 | 若 nlink>1 且 store 不在选区：标 `shared_hardlink`，可释放按 0 计或「估算需确认」 | V3 机制；pnpm 实测 `UNKNOWN`（未测） |
| 多卷/外置盘 | 每个卷独立计算（dev 不同即不合并 inode）；`statfs` 按 `f_mntfromname`/dev 分组；跨卷移动隔离是复制+删除（V3 只验证同卷） | 分别显示每卷；跨卷隔离时「源卷已释放、隔离卷新增相同大小」 | V3（同卷）；跨卷 `UNKNOWN` 细节 |
| 网络卷/SMB/NFS | 可能无 `st_blocks` 意义、stat 慢、不支持 flock；扫描前检测 `statfs` fstype，非本地卷只读大小分析，不提供自动清理（至少 R1 如此） | 「网络/外置卷：仅分析，不自动清理」 | 未测，标设计约束 |
| Time Machine 本地快照 | 已删除文件可能仍被快照引用，`df` 不回升；无公开用户态快照列表 API（`tmutil` 存在但需权限，未验证） | 提示「本地快照可能仍占用空间」；不承诺精确 | `UNKNOWN` |
| 废纸篓 | 移入 `~/.Trash` 或 `NSFileManager.trashItem`：同卷 rename 不释放；清空 Trash 由用户/系统完成 | 「已移入废纸篓（未释放空间）」；不把该量计入已释放 | V3 机制等价 |
| 隔离区 | 同卷 rename 不释放；跨卷复制后删除源（源释放、目标新增）；定期清理策略由用户控制 | 隔离页单独显示占用；结果页分「已释放」「待清空隔离区」 | V3 实测 `mv` 后 df 不变、删除后 +64MiB |
| 云端占位（iCloud dataless） | `st_blocks` 很小/0、`st_size` 为逻辑大小；不触发下载（不用 `NSFileManager startDownloadingUbiquitousItem`）；不删除云盘目录（`~/Library/Mobile Documents`、iCloud Drive 路径列入默认保护） | 逻辑与占用分列；路径标记云同步 | 未测，设计约束 |
| 已删除但仍被进程打开的文件 | 删除后空间不释放直到进程关闭句柄；无法准确枚举（`lsof` 可能需权限/很慢） | 结果提示「若文件正被进程使用，空间可能延后释放」 | `UNKNOWN` 实测 |
| 清理期间其他进程写入 | `statfs` 差值含外部噪声 | 双数字展示：按项统计 + 卷变化 | V3 显示 df 粒度噪声 ±4KB |

## 4. 计算流程（伪代码级）

```
scan(root) -> Snapshot {
  entries: [ { path, dev, ino, nlink, blocks, size, kind, mtime } ],
  errors: [ { path, code } ],
  volume: { dev, fstype, total, avail_at_scan }
}

estimate(selection, snapshot):
  items = canonicalize_overlaps(selection)        // 父项覆盖子项
  inode_use = count inode occurrences *within snapshot*  // 仅作为“全部链接是否都在选区内”的保守依据
  seen = {}
  for item in items:
     for file in item.files (hardlink-aware, symlink not followed):
        key=(dev,ino); if key in seen: continue
        seen[key]=true
        if nlink==1: reclaimed += blocks*512
        elif inode_use[key] == nlink && all in selection: reclaimed += blocks*512
        else: shared_hardlink += blocks*512
  clone_uncertain = (fstype == "apfs" && reclaimed > 0)
  return { allocated_unique, reclaimable_est, shared_hardlink, clone_uncertain, selected_logical ... }

execute(plan):
  before = statfs(volume)
  for item in plan.items:
     revalidate(item)              // 见 cleanup-execution.md
     outcome = delete or move_to_quarantine
     if permanent && outcome.ok: freed_by_items += item.reclaimable_est (按实际删到的文件重算)
     if quarantine && outcome.ok: quarantined += measured_bytes
  after = statfs(volume); volume_delta = after.avail - before.avail
  report { freed_by_items, quarantined, volume_delta, per_item_outcomes, errors }
```

- 「按实际删到的文件重算」：执行器在删除每个文件成功后再累加其 blocks（而非用计划期数字），删除失败/跳过的文件不计。
- 不重复计算：`canonicalize_overlaps` + inode 去重 + 规则归属唯一化，三重防线。

## 5. 卷可用空间采样

- 采样点：`/` 所在卷（APFS 容器共享空间）、外置卷、隔离区所在卷。
- 用 `statvfs`：`avail_bytes = f_bavail * f_frsize`（macOS 实测 `f_frsize=4096`，`f_bsize=1048576`，V3）。
- 结果页两行：**实际释放（逐项累计）** 与 **卷可用空间变化（清理前→后）**，不一致时给出解释（其他进程、快照、clone、硬链接、句柄未释放）。
- 估算与实测差异 >20% 或方向相反时，不隐藏，直接展示「统计差异说明」。

## 6. 禁止事项（写入测试门禁）

1. 不得把 `quarantined_bytes` 加进 `freed`。
2. 不得把 `Logical Size` 作为「可释放」主数字（详情可并列展示）。
3. 不得对 `nlink>1` 文件默认计入可释放。
4. 不得声称 APFS clone 精确去重。
5. 不得用 `du -sk` 的输出替代自行统计（`du` 不识别 clone、不区分选区内硬链接语义，V3 已证）。
6. 不得在清理计划执行后再沿用计划期的「已释放」数字；必须按实际结果重算。
7. 估算含 `clone_uncertain` 时 UI 必须带「估算」标记（非颜色单一提示，同时有文字）。

## R0.1 口径增补（权威）

- 保持七类：Logical Size、Allocated Size、Unique Allocated Size、Estimated Reclaimable Size、Selected Cleanup Size、Quarantined Size、Actually Freed Size；普通用户界面只显示理解所需项（预计释放/已删除文件已知占用/观察到卷变化/未释放隔离空间），技术详情折叠完整口径。
- **强制一致性**：同一目录不被多分类重复累加；Worktree 与其内部 target 不重复计入总量（Worktree total = build + source + other）；父子目录不重复累计；硬链接按 `(dev,ino)` 去重；APFS Clone/共享块无法精确时不得显示虚假精确值（标「估算/实际释放可能更少」）；移入废纸篓/隔离区不计已释放（R1 无隔离入口）；失败/跳过不计已删除容量；不可访问目录显示「—」不计 0；卷可用空间变化仅作对照、不无条件归因本次清理（可能受其他进程/快照影响）。
- 原型数据一致性已由真实浏览器用例 `NEG-08`、`SMART-07/08` 等断言：首页汇总、项目总计、详情、确认弹窗、结果、历史数字相互一致；R1 真实实现必须维持同一不变量并由单测覆盖（`accounting.rs`）。
