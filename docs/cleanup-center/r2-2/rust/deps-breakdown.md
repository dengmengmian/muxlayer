# deps 空间归因（CodeLeveler，只读）

采样：2026-12-29 07:32 CST；明细原始数据见 `docs/dev/cleanup-center-r2-2/evidence/codeleveler-target-audit.json`。
证据来源：文件系统元数据（`st_blocks*512`、`nlink`、inode 去重）+ `.fingerprint/<pkg>-<16hex>` 目录与 JSON + 文件名解析；**未执行任何 CodeLeveler 命令**（无 cargo build/test/clean/metadata）。

## 1. 按文件类型

| 文件类型 | 数量 | 逻辑大小 | 分配大小 | 去重后占用（目标级） | 归属等级 |
|---|---:|---:|---:|---:|---|
| 无扩展名可执行（测试/bin） | 843 | 90.25 GiB | 90.25 GiB | 90.25 GiB | 强证据：`<target>-<16hex>` 哈希+目标名命中 `.fingerprint` 单元 |
| `.dSYM` 目录（每可执行一个） | 843 | 130.70 GiB | 130.73 GiB | 130.73 GiB | 强证据：同名哈希+目标名 + dSYM 结构（Info.plist/DWARF/Relocations） |
| `.rlib` | 1,432 | 8.40 GiB | 8.40 GiB | 8.40 GiB | 强证据：哈希+目标名（`lib<target>-<hash>.rlib`） |
| `.rmeta` | 4,626 | 5.43 GiB | 5.43 GiB | 5.43 GiB | 同上 |
| `.dylib`（proc-macro） | 70 | 0.26 GiB | 0.26 GiB | 0.26 GiB | 同上 |
| `.d`（dep-info） | 5,539 | 0.04 GiB | 0.04 GiB | 0.04 GiB | 强证据 5,530；弱 9（哈希不在 fp，~0） |
| `.dSYM` 未哈希（`libcua_driver_sdk.dylib.dSYM`） | 1 | 0.13 GiB | 0.13 GiB | 0.13 GiB | 未归属（保留） |
| 未哈希 `cua_driver_sdk.d` / `libcua_driver_sdk.rlib` / `.dylib` | 3 | 0.11 GiB | 0.11 GiB | 0.11 GiB | 未归属（保留） |
| 其它（`long-type-*.txt` 0 字节×2） | 2 | 0 | 0 | 0 | 极小，按后缀白名单未纳入 → 保留 |
| **合计** | 13,368 | 235.29 GiB | 235.35 GiB | 235.35 GiB | 强归属 13,355 条 / 235.10 GiB（99.9%） |

说明：`.dSYM` 目录的"逻辑/分配"为目录内文件求和（每目录 8 个文件）。分配字节按块计，目录本身块不计（与 `TreeSnapshot` 口径一致）。目标级去重已按 inode 计一次；deps 与 incremental 共享 881 inode（2.94 GiB）。

## 2. 归属规则（如何得到"强证据"）

1. `.fingerprint` 快照解析：目录名 `<pkg>-<16hex>`；内部只允许 `invoked.timestamp`、`dep-*`、`<kind>-<target>[.json]` 的普通文件；`lib/bin/test/example/build-script/run-build-script` 标记文件必须有对应 `.json`；从 `test-lib-<x>`、`test-bin-<x>`、`test-integration-test-<x>`、`lib-<x>` 等还原规范化目标名集合。
2. deps 产物匹配：`<name>-<16hex><suffix>`（后缀白名单：空、`.d`、`.rlib`、`.rmeta`、`.dylib`、`.so`、`.a`）；库后缀去掉 `lib` 前缀；要求 **哈希命中已验证单元 且 规范化目标名 ∈ 该单元目标集合**；`.dSYM` 目录要求子树完全符合 dSYM 结构、无符号链接。
3. `.rcgu.o`：dot/legacy 需哈希+目标名+有效目标文件头（dot 允许与已验证增量会话同 inode 的硬链接证据）；active 格式（无指纹哈希）需要对象内部证据，见 `stale-cgu-analysis.md`。
4. 未命中/未通过校验者一律列为 residual，不进入任何单元条目。
5. 单元身份 = `.fingerprint/<pkg>-<16hex>`（每个目录唯一）；同一物理文件只属于一个单元。

## 3. 重复与变体（为什么这么大）

- 可执行：482 个目标名 → 843 个文件（282 个目标 >1 哈希；`leveler` 6 个、`reconnect_round_identity` 5 个、`web_search_deepseek_real` 3 个…）。每个哈希 = 一次不同元数据哈希的构建（feature 集/依赖图元数据/profile/rustflags 任一变化即变），Cargo 不删除旧哈希文件。
- 库：935 个库名有 >1 哈希（最多 `leveler_client_protocol` 31）。`.fingerprint` JSON：281 种 features 字符串、239 种 profile 哈希、单一 rustc 1.90.0、单一 rustflags。

## 4. R2.2 单元模型下的实测覆盖（只读，07:5x）

Core 扫描探针（`r22_probe`）扫描 `~/Develop/app/dengmengmian/CodeLeveler`：

- CodeLeveler 项目（workspace 合并后 1 项目，另 11 个子项目/consumer 共 12 项目）：`rust_build_artifacts` cleanable，**5,781 单元 / 41,048 文件 / 分配 235.75 GiB / 可回收 232.79 GiB**（shared 2.96 GiB 与 incremental 共享不计入可回收）。
  - test 单元 2,691 个 217.08 GiB；lib 2,815 个 14.02 GiB；bin 17 个 3.56 GiB；build-script 111 + run-build-script 119 个 0.56 GiB；output+test 18 / lib+output 8 共 0.53 GiB。
- residual：未归属 111 项 247 MiB（deps 17 项 246.3 MiB：`cua_driver_sdk.*` 4 + dSYM 1 + 极小 `.d` 9 + `CACHEDIR.TAG` 等；`.fingerprint` 94 个目录 696 KiB）；受保护 0。
- 同次扫描 incremental 可清理 66.74 GiB（3,659 cleanable + 16 unknown `dep-graph.part.bin` working session）。合计估算可清理 **约 299.5 GiB**（对比 R2.1：64.82 GiB increment + 0 profile）。
