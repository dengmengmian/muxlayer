# Rust 构建产物清理（Rust Cleanup）— R0.1 修订版

> 状态：**R0.1 权威**（替代 R0 原 `product/rust-cleanup.md` 中的 R1 范围、四模式与锁模型描述）。依据：`research/cargo-sweep.md`、`validation/feasibility-results.md` V2、`docs/dev/cleanup-center-r0-1/decisions.md` D2/D3/D11/D8、`docs/dev/cleanup-center-r0-1/security-corrections.md`。
> 阶段：**R1** 增量缓存安全清理 + 目录发现/统计；**R2** 精细清理。本文件所有「R1」结论可直接进入实施；标 `[INFERRED]`/`[UNKNOWN]` 的必须在 R1 前置验证任务中确认。

## 1. R1 支持范围（硬边界）

| 清理对象 | R1 策略 | R2 规划 |
| --- | --- | --- |
| `<profile>/incremental/` 下经结构校验的增量缓存单元 | **支持清理**（满足全部安全条件后直接删除） | 保持 |
| `.fingerprint` | **仅统计**，不独立删除 | 评估旧指纹（需重建正确性验证） |
| `deps` | **仅统计** | 评估旧依赖产物/按时间与容量 |
| `build`（build script 输出） | **仅统计** | 评估 |
| `debug` / `release` profile 根 | 整体占用分析与展示（生命周期：`debug`/`release`） | 仍不做整目录删除 |
| `doc` | 识别与统计 | 评估 |
| 自定义 `target`（`.cargo/config.toml` 的 `build.target-dir` / `CARGO_TARGET_DIR`） | **支持发现与统计**；其下 incremental 与默认 target 同规则 | 全量模式 |
| 自定义 `build-dir`（`build.build-dir` / `CARGO_BUILD_BUILD_DIR`；`cargo metadata.build_directory`） | **支持发现与统计**；其下 incremental 同规则 | 全量模式 |
| 共享 `target`（多个项目/workspace 共用同一路径） | **独立展示，默认保护**（不可清理） | 需显式用户逐项目确认模型 |
| 独立候选二进制（`target/release/<bin>`、`target/<triple>/<profile>/<bin>`、用户保留版本） | **默认保护**，不可勾选 | 仅允许自定义逐项确认（不承诺自动） |
| 未知文件/目录（手动放入 target 的任意文件、脚本输出、非 Cargo 布局、symlink） | **默认保护**并展示 | 同左 |
| `~/.cargo/registry/*`、`~/.cargo/git/*`、`~/.cargo/bin`、`~/.rustup` | 不扫描/不清理（永不或仅全局缓存页只读展示） | 全局缓存页只读；清理另行评估 |

**禁止**：为了扩大 R1 可清理容量而删除无法可靠确认的 Cargo 内部文件；不得假设 `.fingerprint`/`deps`/`build` 全可清理；不得整删 target；不得把未知文件按时间较早归为 A 类。

## 2. 发现（R1）

1. 只扫描用户配置的开发根目录（多根，见 `product/developer-cleanup.md`）；发现 `Cargo.toml`（跳过 `target`/`.git`/`node_modules` 等）。
2. 对每个候选执行 `cargo metadata --format-version 1 --no-deps --manifest-path <Cargo.toml>`；**环境净化**：移除继承的 `CARGO_TARGET_DIR`/`CARGO_BUILD_BUILD_DIR`/`CARGO_BUILD_TARGET_DIR`（项目自身 `.cargo/config.toml` 与 Cargo 配置仍被 cargo 正常解析）；不构建、不联网（`--no-deps`；超时 10s，失败→该候选标记 `Unknown`，不清理）。
3. 按 `workspace_root` 去重（workspace 成员只处理根一次）；记录 `target_directory`、`build_directory`（若不同）、`packages[].targets[].kind` 以识别二进制候选。
4. 识别 profile 目录：在 target/build 根下查找深度 ≤ 3 的 `.fingerprint/` 父目录（或 `incremental/` 兄弟目录）并核对 `.cargo-lock` 存在；同时支持交叉编译 `target/<triple>/<profile>` 与自定义 profile（`target/ci`）。记录 `rustc -vV`（仅展示；`rust-toolchain.toml` 覆盖不猜测）。
5. 共享路径检测：多个项目/workspace 的 `target_directory`/`build_directory` 解析为同一路径 → 全部标记 `shared=true`、默认保护（不提供清理；即使单个项目勾选也不放行）。`CARGO_TARGET_DIR` 环境指向的共享目录不在自动范围。
6. 每个 `incremental/` 下发现其直接子目录（如 `<crate>-<hash>/`）；对每个子目录做内容结构校验：
   - 仅允许 Cargo 增量产物常见扩展/目录（`.o`、`.bin`、`dep-graph.bin`、`query-cache.bin`、`work-products.bin` 等；以 R1 前置验证在真实 `cargo build` 产物上确认清单，见 §6）。
   - **出现 symlink、未知文件、用户自定义文件、非预期子目录 → 该子目录标「未知，保留」**（不清理），并在详情列出。
   - 不递归删除 `incremental/` 本身，只对通过结构校验的子目录生成候选；目录内任何一项未知 → 整个子目录不进入候选（保守）。
7. 白名单原则：只有「profile 目录内 `incremental/<unit>/` 且通过结构与保护校验」的单元进入 R1 候选；其余全部为「仅统计」或「受保护」。

## 3. R1 清理语义

- **轻量（R1 唯一模式）**：清理经校验的 incremental 单元；**直接删除**（D3：确认归属、确认可再生、显式用户确认后允许直接删除，立即释放空间）；不进入隔离区。不要求重建后恢复原样，但必须保证 `cargo build` 可成功重建（R1 真实验收）。
- 默认不勾选任何候选？R0.1 决策：按当前场景默认勾选符合条件（超过保留期 `keepDays` 默认 7 天且未在构建）的 incremental 单元；用户可逐项/批量取消；计划只包含显式/默认选中的集合。
- 保留期：`keepDays` 来自设置（默认 7）；「最近活动」仅用 mtime 证据（不使用 atime），只用于展示与保留期条件；不承诺「最近使用」。
- 执行前复核只允许跳过/缩小，不扩大。
- R1 不提供标准/完整/自定义模式；原型在完整模式展示的未来模式仅用于评审，**R1 实施原型中不出现**（D10）。

## 4. Cargo 锁与并发模型（R0.1 重点修订）

证据等级标注：R0 V2 `[RUNTIME_VERIFIED]` 观察到本机 Cargo 构建期间持有 `<profile>/.cargo-lock` 的 flock（`flock(LOCK_EX|LOCK_NB)` 返回 EWOULDBLOCK / errno 35），构建结束后可获取。**尚未验证**：不同 Cargo 版本（旧版不使用 `.cargo-lock`）、不同 profile/target/build-dir 的锁粒度、`cargo check`/`cargo test`/`cargo build` 各子命令、`rustc` 直接调用、IDE/rust-analyzer 构建、跨平台差异 → `[UNKNOWN]`，列入 R1 前置验证 T1。

### 4.1 R1 必须实现的锁协议

1. **扫描状态只是时刻快照**：计划中记录发现时的锁状态，但**不**复用为执行依据。
2. **执行前重新验证**：用 `cargo metadata` 再跑一次确认 `target_directory`/`build_directory` 未变；对每个受影响 profile 目录的 `.cargo-lock` 重新打开并验证 inode（`dev,ino`）与计划快照一致（防止文件被替换）。
3. **持锁删除**：执行器对每个涉及 profile 的 `.cargo-lock` 加 `flock(LOCK_EX|LOCK_NB)`（按固定顺序避免死锁），**成功获取后持续持有直到该 profile 的删除全部完成**，再释放。持有失败（EWOULDBLOCK）→ 该 profile 所有条目 `Skipped(Blocked: build_in_progress)`。**不允许**「检查一次锁 → 释放 → 开始删除」。
4. **锁文件缺失/变化/被替换**：`.cargo-lock` 不存在、不是普通文件、`(dev,ino)` 与计划不一致、或打开失败 → `Unknown`，**阻止**（R1 保守：不清理该 profile 的 incremental）；不得用「没锁 = 没在构建」的推断。
5. **锁范围**：每个 `<profile>` 或 `<triple>/<profile>` 目录各自持有 `.cargo-lock`；R1 逐个 profile 验证与持锁，不假设单个锁覆盖整个 target 或整个 workspace。共享 target 已被默认保护。
6. **工具链差异**：记录 `rustc -vV` 与 Cargo 版本；R1 前置验证仅在验证过的 Cargo 版本/行为上宣称互斥；行为不同或版本未验证 → 保守阻止该候选（`Unknown`），UI 如实说明。
7. **非 Cargo 构建进程**：直接 `rustc`、`build.rs` 子进程、Make/Task 运行器、已运行二进制）无法通过 Cargo 锁推断 → 标 `[UNKNOWN]`；R1 文案不声称覆盖；检测到可读进程 cwd 位于项目（R2 可选）仅作提示。若无法证明安全互斥（例如用户正在运行 cargo 但锁不可读/版本未验证）→ 阻止/跳过。
8. **计划失效**：计划生成超过有效期（默认 10 分钟）或复核发现状态变化 → 计划失效需重新生成；执行阶段只能 `Skipped` 不能新增对象。
9. **目录替换/TOCTOU**：删除时以 fd 相对操作（`openat` 打开 profile 目录与目标单元，`fstat` 核对 `(dev,ino)` 与计划一致，`unlinkat`/递归逐项删除并每项检查）；任何不一致 → 中止该单元并报 `Skipped(Changed)`；平台层可在后续用 `getattrlist` 辅助（D11，最小 unsafe/安全封装，R1 非必需）。
10. **并发执行**：全局同时只允许一个清理计划执行；同 profile 的清理与另一计划互斥。

### 4.2 记录字段（`cleanup_history_items` / plan snapshot）

- `scenario_key`/`project_id`、`target_dir`、`build_dir`、`profile`、`triple`、`unit_path`、`planned_bytes`、`dir_identity(dev,ino)`、`lock_path`、`lock_identity(dev,ino)`、`lock_state_at_scan`、`lock_state_at_revalidate`、`cargo_version`、`rustc_commit`、`evidence_level`（`RUNTIME_VERIFIED`/`SOURCE_VERIFIED`/`INFERRED`/`UNKNOWN`）。
- 结果行：`Completed`/`Skipped`/`Blocked`/`Failed`/`Cancelled`/`RecoveryRequired?`（R1 无隔离，`RecoveryRequired` 不用于直接删除；仅部分失败保留原样）。

## 5. 保护与未知

- 候选二进制（根级非 incremental 产物）、未知文件、`.cargo-lock`、`CACHEDIR.TAG`、用户手动放入 target 的文件：默认保护（D3/D12）。
- 共享 target：默认保护（独立分组显示）。
- 正在编译/构建状态未知：阻止；不提供绕过。
- symlink：不跟随，发现即该单元/子目录标未知保留。
- 保护规则（用户路径/模式/项目）优先于清理规则与勾选。

## 6. R1 前置验证任务（失败即缩小范围，禁止降低安全标准）

| 编号 | 验证 | 方法（独立临时目录，禁止真实项目） | 失败处理 |
| --- | --- | --- | --- |
| T1 | Cargo 锁行为在已验证的最低/当前 Cargo 版本、`cargo build/check/test`、debug/release/custom profile、自定义 build-dir 下一致持有 `.cargo-lock` | 实际 `cargo build` 期间尝试 flock（非阻塞）观察 EWOULDBLOCK；结束后可获取；记录版本 | 若 `check`/旧版不持锁 → 将 `check` 子命令或该版本标 `Unknown` 并阻止；R1 只对已验证命令开放清理 |
| T2 | `incremental/<unit>/` 真实文件结构（含 `.o`/`.bin`/未知文件/symlink） | 构建真实小项目（workspace、多 profile、custom target/build-dir）后遍历 | 调整结构白名单；未知/非标准一律保留；无白名单可用则 R1 不提供 incremental 清理并评审 |
| T3 | 持锁删除与重新构建 | 持锁时并行执行 `cargo build`（预期阻塞等待/失败但不破坏）；清理后 `cargo build` 成功；对比增量构建成本 | 如无法互斥 → 停止 R1 清理，重新评审方案 |
| T4 | `cargo metadata` 自定义 target/build-dir、旧版 Cargo 字段缺失 | 临时项目 `.cargo/config.toml` + `--profile ci`；检查 `build_directory` | 字段缺失回退 target 并标 `Unknown`；旧版不支持则明确能力边界 |
| T5 | 删除过程中目录身份变化/文件被替换 | 单测注入 rename/替换（TOCTOU 构造），断言跳过且不误删 | 修实现或缩小到只删已验证单元 |

## 7. R2 精细清理（延后，不在 R1）

R2 通过独立测试评估：旧 `.fingerprint`、旧工具链产物（指纹 rustc 哈希，实验性）、长期未使用依赖、自定义 Profile、完整 Cargo 清理、按容量清理。必须验证：清理后重新构建正确性、增量构建成本变化、实际收益/风险、跨 Cargo 版本兼容；任何一项不成立则保留仅统计。标准/完整/自定义三种模式仅作为 R2 目标原型展示。

## 8. 与 cargo-sweep 的复用结论（R0 研究保持）

- 不依赖其 crate（无 lib）或 CLI（unmaintained、无锁、atime、失败仍计数）。
- 借鉴思路（MIT 合规）：`.fingerprint` 父目录发现、指纹 JSON `rustc` 哈希思路；不复制代码；若复制片段保留 Viktor Holmgren MIT 声明。
- 主方案：`cargo metadata` + 自研清理核心 + R1 前置验证过的锁协议。

## 9. R1 真实验收（独立临时 Cargo 工程，不触碰真实用户项目）

构造并运行：普通项目、Cargo Workspace（多 package）、自定义 target、自定义 build-dir、共享 target、多 Profile、正在编译、状态未知（无锁/缺锁文件）、保留候选二进制、含未知文件、全部受保护/无可清理内容、多 Worktree（同一仓库两个 worktree 各自 target）。

断言：
- 识别准确的 target/build 目录与 profile；未知文件/候选二进制/共享 target 不可选、不被删；
- 正在编译时阻止；无锁文件时保守阻止；计划/弹窗/结果/历史只含所选对象；
- 清理后在临时项目执行 `cargo build` 成功；未知文件仍在；未选项目/Worktree 不受影响；
- 部分失败（模拟复核跳过/权限拒绝）保留未完成项、不计数为已释放。

## 10. Mermaid：R1 识别与锁定清理流程

```mermaid
flowchart TB
  A["多开发根发现 Cargo.toml"] --> B["cargo metadata --no-deps（净化环境变量）"]
  B --> C{"workspace_root 去重 / 失败?"}
  C -- "失败" --> U["Unknown：仅展示，不清理"]
  C -- "成功" --> D["target_directory + build_directory + profiles"]
  D --> E{"多项目共享同一路径?"}
  E -- "是" --> P1["共享 target：默认保护"]
  E -- "否" --> F["结构校验 incremental/<unit>（未知/symlink 保留）"]
  F --> G{"扫描快照：.cargo-lock 存在? 可读? 版本已验证?"}
  G -- "否" --> U2["Unknown：阻止（不清理）"]
  G -- "是（空闲）" --> H["生成计划快照（目录身份/lock inode/持久化）"]
  H --> I["确认 → 执行前复核 metadata + 身份"]
  I --> J{"flock(LOCK_EX|LOCK_NB) 获取且持续持有?"}
  J -- "失败" --> S["Skipped（正在编译）"]
  J -- "成功" --> K["fd 相对删除经校验 incremental 单元 → 释放锁"]
  K --> L["结果/历史：实际释放 vs 卷变化；未选/未知保持原样"]
```