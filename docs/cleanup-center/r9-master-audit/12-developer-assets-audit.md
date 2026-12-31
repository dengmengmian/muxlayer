# 12 开发资产审计与真实数据

## 1. 当前开发资产引擎

| 生态 | 发现条件 | 生成候选 | 证据/校验 | 默认选择 | 实测（真实 HOME 开发扫描） |
|---|---|---|---|---|---:|
| Rust | `Cargo.toml`（635 个探针 → 47 个合并后项目；6 metadata 失败；11 未验证 cargo 声明） | incremental session unit（569 个 `Candidate`）；profile 级 `rust_profile_artifacts` / `rust_build_artifacts`（7 个资产） | Cargo 锁 `.cargo-lock`、session 快照、指纹 hash 集、对象头、硬链接、锁持有检测 | incremental 按 `keep_days`（默认 7 天）选中；profile 资产仅 stale 且全结构验证通过 | 累计项目 cleanable 74.43 GB（incremental 35.67 GB + profile 38.76 GB） |
| Node.js | `package.json` | `node_modules`（322 个）；`.next/cache` 等（1 个 `.turbo`？总计 322+ 1 node_cache） | `tree_snapshot` + 包/锁文件/workspace/electron/PNP 文本证据 | 全部 `node_modules` 不默认（`requires_reinstall/network=true`） | `node_modules` 分配 6.09 GB，可清理 296 个合计 4.16 GB；26 个因保护/无 package.json 等不可清理 |
| Python | `pyproject.toml`/`requirements.txt`/`setup.py` | `.venv/venv`、`__pycache__`、`.pytest_cache`/`.mypy_cache`/`.ruff_cache`（每项目深度 8 walk） | `pyvenv.cfg`、`pyproject`/lock 恢复依据、editable/.pth 提示、`__pycache__` 校验 | venv 高风险不默认；缓存可默认 | `python_cache` 4 项（0.59 MB，3 可清理）；`python_venv` 1 项（4 KB） |
| Swift | `Package.swift` | `.build`（1 个，770 MB） | `tree_snapshot`；含 checkouts/repositories 阻塞 | 高风险 + `requires_network=true` | **`cleanable=0`**，未产生可清理候选（覆盖缺口） |
| Go | `go.mod` | 项目无候选；全局 `GOCACHE` 官方命令 | 工具版本/路径白名单 | 全局官方命令 | 当前环境全局 cleanable 资产 0（14 条全局缓存条目只读/缺失；R2.1 历史记录 Go+pip 142.5 MiB） |
| 其他语言 | 无 Cargo/package/pyproject/Package.swift 仅记为 Git/Other | 无 | — | — | 无规则 |

## 2. 当前真实 HOME 开发扫描结果（release harness，60.7 s，只读）

- 项目：**1,306**（R8 记录 1,304，差异来自扫描时刻文件变化）；仓库 96；worktree 106（主 96 + linked 10：integrated 1 / needs_review 1 / blocked 2 / inaccessible 6 / prunable 1）。
- 项目状态：cleanable 301、idle 864、protected 130、unknown 11。
- 项目总占用（分配空间）：**130,530,209,792 B = 121.57 GiB**
  - build **99,809,075,200 B = 92.95 GiB**
  - source 17,844,903,936 B = 16.62 GiB
  - deps 6,258,343,936 B = 5.83 GiB
  - other 6,617,886,720 B = 6.16 GiB
- 项目可清理合计：**78,583,189,504 B = 73.19 GiB**，精确拆分为：
  - Rust incremental `Candidate` reclaimable：35,667,451,904 B（33.22 GiB）；对应 incremental row allocated 49,838,034,944 B（差 14.17 GB 为 nlink>1 共享硬链接 + 受保护/未知行）
  - profile 资产 cleanable：38,758,223,872 B（36.10 GiB）= `rust_build_artifacts` 38,626,639,872 + `rust_profile_artifacts` 131,584,000
  - Node `node_modules` cleanable：4,157,362,176 B（3.87 GiB）
  - Python cleanable：151,552 B
  - 合计 35,667,451,904 + 38,758,223,872 + 4,157,362,176 + 151,552 = **78,583,189,504 B**（与 projectsCleanable 完全一致）
- `build - cleanable` 的每项目正值合计 **25,362,903,040 B（23.62 GiB）**，但全量 build - 全量 cleanable = 21,225,885,696 B（19.77 GiB）：因为部分项目的 cleanable 包含 `deps`（node_modules/venv），不能直接与 build 相减；`protected_bytes` 当前定义是 `build_bytes - cleanable_bytes`（`scan.rs:analyze_one` 末尾），存在**口径混叠**：当 cleanable 包含 deps 时可能被 clamp 为 0 或掩盖 build 内受保护部分。建议拆成 `build_cleanable / deps_cleanable / build_protected_reason` 独立字段（见 23）。
- 资产明细（`assetKinds`）：

| 资产类型 | 数量 | 可清理数 | 分配字节 | 可回收估算字节 | 共享硬链接字节 | 默认选中 |
|---|---:|---:|---:|---:|---:|---:|
| node_modules | 322 | 296 | 6,093,758,464 | 5,973,671,936 | 120,086,528 | 0 |
| rust_build_artifacts | 5 | 5 | 82,546,671,616 | 38,626,639,872 | 43,920,031,744 | 0 |
| rust_profile_artifacts | 2 | 2 | 141,438,976 | 131,584,000 | 9,854,976 | 0 |
| python_cache | 4 | 3 | 593,920 | 593,920 | 0 | 3 |
| python_venv | 1 | 1 | 4,096 | 4,096 | 0 | 0 |
| swift_build | 1 | 0 | 770,117,632 | 770,117,632（**cleanable=false 仍返回非零 reclaimable**） | 0 | 0 |

注：`AssetCandidate.reclaimable_bytes` 在 `cleanable=false` 时仍可能非零（`make_tree_asset` 直接取 snapshot.reclaimable，仅 `projectsCleanable` 过滤 `cleanable`），这是指标污染点。

## 3. 历史 361.81 GiB vs 97.23 GiB（R2.1 原始证据）

`docs/cleanup-center/r2-1/accounting.md` 明确记录该历史快照（2026-12-29，`~/Develop/app`）：

- 项目 1,548 / 仓库 381 / worktree 400；总额 387.19 GiB；构建 361.81 GiB；项目可清理 97.23 GiB + 全局 0.14 GiB。
- 264.58 GiB 差额分解（当时实测）：
  1. CodeLeveler（Cargo 1.90）debug `deps` 233.78 GiB + build/examples/根输出约 2 GiB：因 `cua_driver_sdk.d` 未哈希、Swift 符号链接导致整个 profile bundle 阻塞不可清理（**当时数据**）。
  2. `src-tauri` debug deps 约 33.5 GiB 新格式 stale CGU 对象无当前硬链接证据，bundle 阻塞。
  3. 受保护最终二进制/根输出 0.64 GiB。
  4. build/examples/fingerprint 统计目录（当时不提供清理）约 3.8 GiB。
  5. incremental 未知条目 1.08 GiB + 未知保护 0.21 GiB。
  6. 非 Rust 项目/源码/依赖缓存约 25.38 GiB。
  7. 共享/重复统计约 23.37 GiB（incremental↔deps 硬链接、worktree 与项目共享 target 不重复相加）。
  8. 元数据失败项目 25 个 + 扫描时并发构建导致的 7 个权限错误。

**本轮复核结论**：
- 这两个数字**不能直接相减**得到“漏扫”，它们是不同口径：`buildBytes` 是项目下第一层目录名（target/build/dist/out/...）的分配字节硬链接去重总和；`cleanableBytes` 是经过证据链验证、且扣除共享硬链接后的“可回收估算”。R2.1 文档还指出 profile 组件相加 > buildBytes（重叠 23.37 GiB），任何简单相加会重复统计。
- 历史快照数据已不存在（工作区已没有 CodeLeveler 302 GiB target 等数据；当前 HOME 全部项目只 121.57 GiB）。**无法在本轮回放历史数据**；已用当前快照完成同口径对账（上一节），并保留 R2.1 原始分解作为历史解释。
- 当前对账结论：99.81 GB build 中，Rust cleanable 74.43 GB（其中 incremental 35.67 + profile 38.76）、node build 可清理 4.16 GB（实际是 node_modules 在 deps 口径）、其余 21–25 GB 为受保护/未知/非 Rust 名称命中目录/非默认资产（如 Swift 770 MB、Git 0.89 GB `build` 目录等）。**名称命中的 `build/target/dist/out` 被计入 buildBytes 但无对应规则**是 KPI 虚高的结构性原因（夹具 `user_target_docs`/`node_generic_build` 已证实：个人 `target` 文档目录 8 KiB 被计入 build 且 cleanable=0）。

## 4. 发现的问题与建议

1. `size_project` 的 build 分类基于第一层目录名（`BUILD_DIR_NAMES`：target/build/dist/out/.next/.nuxt/.turbo/.build/deriveddata），与“可验证可清理”脱钩 → 报表口径误导。应改为由规则引擎返回 `cleanable/protected/unclassified` 分类，而不是按名字预设。
2. Rust split build-dir 在 Cargo 1.98 下 profile 无法发现（见 25/R9-005）：真实用户使用 `[build] build-dir` 时项目显示 Idle、无候选；`scan_rust_test` 已因此失败。
3. `reclaimable_bytes` 在 `cleanable=false` 时非零；建议只有 cleanable 才填 reclaimable 或增加 `potential_reclaimable_bytes` 字段。
4. Rust incremental 与 profile bundle 统计重叠/共享硬链接必须保持显式 `shared_hardlink_bytes`，UI 不得把 allocated 当可回收。
5. 语言覆盖与项目发现：仅识别 Rust/Node/Go/Python/Swift/Git；Java/Android/Docker/CMake 项目只在有 `.git` 时以 Git 项目出现；Go 无项目级规则；Swift 资产当前不可清理。
6. Python 深度 8 walk 与每个资产独立 tree snapshot 是 analysis 18.5 s 的主因之一；应在统一 inventory 上按 marker 派生，不重复遍历。
