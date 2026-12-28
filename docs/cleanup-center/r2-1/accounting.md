# R2.1 空间统计复核与历史估算修正

所有数字为真实用户目录 `~/Develop/app` 只读扫描的物理分配估算（`blocks*512` 累计，硬链接按 inode 去重），不是实际释放量；本轮对真实目录的删除授权为零。实际删除/重建验证仅在隔离 lab 进行。

## 1. 统计模型（统一对象模型）

- `allocated_bytes`：已分配物理块；`reclaimable_bytes`：删除该对象后**可能**回收的已分配字节（扣除同批次/跨硬链接共享部分）；`shared_hardlink_bytes`：仍被其他硬链接引用的共享份额。
- 硬链接：同一 inode 在跨 incremental/deps/profile 统计中只计一次物理空间；incremental 单位可 reclaimable 只计算 `nlink<=1` 文件；bundle 的 allocated 含共享份额但 `reclaimable` 扣 shared；项目 `buildBytes`/totals 已按 inode 去重，因此 **profile 组件分配的简单相加 > buildBytes**（最终快照：组件和 382.65 GiB vs Rust build 359.28 GiB，差约 23.37 GiB 是增量/deps 之间硬链接重叠）。任何将 Incremental、Profile bundle、Worktree buildCleanable 简单相加的做法都会重复计数。
- Worktree：额外 Linked Worktree 总占用 1.49 GiB（buildCleanable 0.18 GiB）；全部 worktree 记录（含主树 total 325.05 GiB）中主工作树与项目列表共享同一批目录，totals 只计项目一次；Worktree 的 `buildCleanableBytes` 与其项目候选重叠，不加入全局可清理估算。
- 卷可用空间变化受并发写入影响；删除硬链接/文件仍被打开不保证立即回收，因此 UI 只展示“估算可清理”，不声称已释放。

## 2. R2 历史估算 vs R2.1 最终（同一真实目录，只读）

| 分类 | R2 历史报告 | R2.1 最终快照（2026-12-29 00:55:45 CST） | 变化 | 变化原因（数据变化 vs 算法变化） |
|---|---:|---:|---:|---|
| 项目总占用（已知分配） | 181.3 GiB | 387.19 GiB | +205.9 | **数据变化**：其他 Agent 持续构建 CodeLeveler（target 本轮从约 161 GiB 增长到 302 GiB），另有本轮构建产物/工作区变化；统计口径也修正（workspace 成员合并） |
| 构建产物 | 156.9 GiB | 361.81 GiB | +204.9 | 同上，主要 CodeLeveler debug deps/incremental 增长 |
| Rust Incremental（可清理） | 26.18 GiB / 605 候选 | **91.06 GiB**（reclaimable，4120 cleanable units；allocated 106.37） | +64.88 | 算法扩大：固定 1.90 项目开放 + 已安装 pinned 安全解析 + 对象头/硬链接证据；数据变化：CodeLeveler 外部构建结束/释放构建锁后其 64.82 GiB 增量从 blocked 变 cleanable |
| Rust Profile bundle（可清理） | 24.53 GiB / 9 bundle | **2.75 GiB**（reclaimable，allocated 3.75 / 9 bundles） | −21.78 | **算法收紧**：deps 必须 fingerprint 哈希交叉校验，CGU 需硬链接/对象头证据；大量 R2 名称白名单口径的 bundle 现被保守阻塞（当前可清理 9 个 bundle 与 R2 数量同为 9，但总额小，原估算含不可证明份额/共享重复） |
| Node.js node_modules | 2.77 GiB | 2.77 GiB（node 1.99 + electron 0.78） | ≈0 | 一致；另有含 .env/AI 记忆/凭据文件的 node_modules 被保护拒绝（未计入可清理） |
| Node.js 项目缓存 | 667 MiB | 665.6 MiB（0.65 GiB） | 一致 | 同上 |
| Go Build Cache + pip | 142.5 MiB | 133.1 + 9.4 = 142.5 MiB | 一致 | 全局官方命令 |
| 已保护/只读内容（项目） | 未单列 | 267.34 GiB（Rust 265.47 + 非 Rust 1.87） | — | CodeLeveler deps ~233.78 GiB + build 等（未哈希 `cua_driver_sdk.d` 与 Swift 产物符号链接阻止）；src-tauri debug deps ~33.5 GiB（新格式 stale CGU 无硬链接）；根二进制/依赖缓存/含敏感文件的 node_modules 等 |
| 未知/未识别 | 未单列（约 105+ GiB 未开放混合） | Rust unknown 行 1.08 GiB + 15 incremental unknown（dep-graph.part.bin）+ 6 个受保护未知条目 0.21 GiB；其余未开放为已识别但受保护/只读结构（见下） | — | 见第 3 节 |
| 全局缓存可清理 | 142.5 MiB | 142.5 MiB（0.14 GiB） | 一致 | Go/pip；pnpm v11 sibling 241 MiB 只读、Cargo/npm/Go mod cache 只读 |
| 去重后预计可清理（项目） | 54.13 GiB | **97.23 GiB** | +43.10 | +64.88 incremental −21.78 profile ≈ +43.10 |
| 去重后预计可清理（含全局） | 54.27 GiB | **97.37 GiB** | +43.10 | 全局 0.14 GiB 未变 |

> 注：R2 原始扫描无逐文件身份快照，无法对 R2 的 26.18 / 24.53 GiB 做同快照重算；上述 R2 列沿用历史报告。R2.1 首次只读（build2，仍为旧归属规则、CodeLeveler 构建锁占用）曾得到 29.07 GiB，后续算法修复与外部数据变化均在上表区分。最终数字随时间变化，CodeLeveler 外部构建仍可能在扫描后继续写入；本表仅代表该时间点。

### 最终快照可清理构成（97.23 GiB 项目）

| 项目/类别 | 可清理 GiB | 说明 |
|---|---:|---|
| CodeLeveler（固定 1.90，pinned 已验证） | 64.82 | 仅 cleanable incremental 单元；debug profile bundle 因 deps 未归属/Swift symlink 阻塞 |
| src-tauri（1.95） | 25.70 | 增量 23.25 + 可清理 profile bundles（debug/win/release 等） |
| MuxLayer 其余项目 | 3.11 | 增量 + profile bundle（对象头证据解锁） |
| 其他 Rust 项目合计 | ≈0.19 | 仅少量已验证增量/根输出 |
| Rust 合计 | **93.82** | 增量 91.06 + bundle 2.75（四舍五入） |
| Node.js node_modules（node+electron） | 2.77 | 22+2 cleanable；10 个 node_modules 因敏感/未知内容保护 |
| Node.js 项目缓存 | 0.65 | `.next/cache` 等 |
| 非 Rust 项目合计 | **3.41** | 含 electron |
| 全局缓存（Go+pip） | 0.14 | 不在项目 totals 内，总计 97.37 GiB |

## 3. 约 105+ GiB “未开放空间”的最终归因

R2 的“剩余 105+ GiB”不是单一垃圾类别，最终快照构建空间 361.81 GiB 中除可清理 97.23 GiB 外，其余 264.58 GiB 的物理构成：

1. **旧/固定工具链大型 Debug deps（最大）**：CodeLeveler（固定 1.90）debug `deps` 233.78 GiB、build 0.54 GiB、examples 0.94 GiB、根二进制约 0.47 GiB；其 bundle 因 `cua_driver_sdk.d`/`libcua_driver_sdk.rlib` 未哈希无法归属、`build/apple-cf-.../out/swift-build/release` 符号链接而整体阻塞。该占用是合法可重建产物但当前证据不足以证明整目录归属，保守保留只读（通过后续对具体非 Cargo 产物做独立归属识别才可扩大，本轮不做无证据白名单）。
2. **新格式 stale Cargo CGU 对象**：src-tauri debug deps 约 33.5 GiB 中大量新格式 `<crate>.<cgu-hash>.<tag>.rcgu.o` 在后续构建后 nlink=1 且当前增量会话中不存在同 inode（仅对象头+crate/指纹结构可验，缺当前 hardlink）；bundle 因单个此类对象阻塞，保守保护。可清理的 9 个 profile bundle 为已通过哈希/硬链接/结构证据的部分。→ 最大可后续安全扩展项（约 30+ GiB），但本轮缺少不依赖弱名称证据的强归属关系，未降低要求。
3. **受保护最终程序/根输出**：各 profile 根 final binary 0.64 GiB、`.d`/rlib/rmeta 等根输出（受 `Cargo 根输出` 保护），正常清理不删除；工作树预清理后才以可再生根输出身份随移除处理。
4. **构建脚本/示例/指纹/文档统计目录**：build 2.66 GiB、examples 0.96 GiB、fingerprint 0.17 GiB、doc 0；当前不提供清理（仅统计），在工作树整体移除预清理后仅已知这些输出才允许随树移除。
5. **Incremental 未知条目**：15 个 `dep-graph.part.bin` 类未识别内容 1.08 GiB（加上 unknown 保护 0.21 GiB）→ 保留，原因显示。
6. **非 Rust 依赖/缓存与源码**：项目总占用中非构建内容约 25.38 GiB（源码、node_modules 2.77 GiB 之外还包括受保护 node_modules 2.5 GiB、venv 0.22 GiB、锁文件等）；全局只读缓存 Cargo registry/source/git ~2.24 GiB、npm 0.21 GiB、pnpm sibling 0.24 GiB、Go module 0.71 GiB 等不开放。
7. **共享/重复统计**：incremental↔deps 硬链接重叠约 23.37 GiB 在 profile 组件和中重复出现但在 buildBytes/totals 已去重；Worktree 与项目共享 target、主工作树 325 GiB 与项目列表同一批目录不重复相加。R2 未开放差额中若有这类重复，不能算作额外可优化空间。
8. **元数据失败项目**：25 个 vendor/workspace 配置异常的 Cargo.toml 无 Rust 候选，占用归入普通项目源码/未构建内容；7 个 `permissionDenied`（快照样本未保留具体路径，观察与外部并发构建时间重叠，未能最终归因；`incomplete=true`、errors truncated 标记），不展示为完整。
9. **正在构建**：最终快照采样时 `buildingProjects=0`，但外部 CodeLeveler 构建在扫描后继续写入；扫描不将其作为可执行授权，计划复核时若锁占用则跳过。

**无法可靠判断/必须继续保护**：CodeLeveler 非 Cargo 输出所在整 bundle、src-tauri stale 新格式对象所在 bundle、手工/未知 ignored 文件、所有 `.env`/密钥/凭据所在 node_modules/venv、只读全局缓存、外部/挂载路径、失效或外部 Worktree。

**本轮实际清理价值（隔离真实删除，非真实目录）**：隔离 lab 真实执行 Rust 轻量/深度/固定 1.90/跨生态/Worktree/取消等 E2E 均成功并重建；未对真实目录执行任何删除。真实目录可清理估算由 R2 54.27 GiB → R2.1 97.37 GiB（其中约 64.8 GiB 增量来自外部数据变化解锁，其余来自算法安全开放；profile 类因安全收紧减少）。