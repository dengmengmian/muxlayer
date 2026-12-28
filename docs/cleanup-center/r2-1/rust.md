# R2.1-B Rust 多版本兼容、空间归因与清理覆盖

## 1. 方法（自主研发，无第三方清理实现）

- 仅使用 Cargo 官方工具链二进制与公开布局/锁协议；不引入 cargo-sweep 等清理引擎。
- 新隔离工具链实验通过直接执行 `~/.rustup/toolchains/<ver>/bin/cargo`（隔离 HOME/CARGO_HOME/RUSTUP_HOME，不写用户 rustup/cargo 配置，不改默认工具链）。
- 文档中的真实用户目录数字为只读 `~/Develop/app` 扫描；真实删除/重建全部发生在独立临时工程。

## 2. Cargo 版本能力矩阵

| Cargo | 版本识别 | 目录布局 | 构建锁协议 | 产物归属 | 真实清理→重建→运行 | 结论 |
|---|---|---|---|---|---|---|
| 1.90.0 | `cargo --version` | metadata 无 `build_directory`，仅支持 `target==build_dir` 的 legacy 布局 | `.cargo-lock` | fingerprint 哈希 + legacy CGU 结构/内部 crate 名 + 目标文件头；active 新格式需增量硬链接 | 通过（隔离真实 1.90） | 已开放（有限布局） |
| 1.94.0 | 同上 | 支持 `build_directory`，同目录/拆分均识别 | `.cargo-lock` | 同上 | 通过 | 已开放 |
| 1.95.0 | 同上 | 同上 | `.cargo-lock`（本机 stable） | 同上；含 stale current-format CGU 对象头证据 | 通过 | 已开放 |
| 1.98.0 | 同上 | 同上 | 构建期间同时持有 `.cargo-lock`、`.cargo-artifact-lock`、`.cargo-build-lock`（已识别为锁文件） | 同上 | 通过 | 已开放 |
| 其他/未知 | 非白名单 | — | — | — | — | 只读（`cargo_version_verified=false` 不生成清理计划） |

验证测试：`tests/r21_rust_test.rs::real_toolchains_190_194_195_198_layout_cleanup_and_rebuild`（真实构建 → 扫描 → 计划 → 删除 → 同工具链重建 → 运行断言）与本轮所有 core 实测通过。

## 3. 固定工具链静态解析与安全探测

- 解析 `rust-toolchain(.toml)`：只读文件（普通文件、≤64KiB、拒绝符号链接）；按 rustup 语义从项目目录向上逐级查找；同目录 `rust-toolchain` 与 `rust-toolchain.toml` 并存保守只读；支持 channel（精确/版本前缀/`stable`）与 `path`（自定义 path 只读）。
- 已安装判定：只在 `RUSTUP_HOME/toolchains` 目录列表中匹配（不调用 rustup）；缺失/未知/未验证版本 → 只读并给出具体原因，扫描不安装不切换。
- 探针：可用的 pinned toolchain 直接执行 `<RUSTUP_HOME>/toolchains/<resolved>/bin/cargo metadata --no-deps --offline`（环境 `RUSTUP_TOOLCHAIN=<resolved>`、`RUSTUP_AUTO_INSTALL=0`、`CARGO_NET_OFFLINE=true`），并验证实际 `cargo --version` 等于解析版本；active 工具链仅用于无 pin 项目与全局探测。
- 配置变化：`pin_key`（文件、声明目录、channel、path、resolved、version）写入候选；计划复核重新解析比较，变化返回 `DIR_CHANGED`。
- 真实用户快照：87 个 Rust 项目（927 次 Cargo metadata 探针，含 workspace 成员合并）：固定 `rust-toolchain.toml` 已安装/已验证项目（1.90.0 等）可开放；缺失 `1.96.0`、`nightly-2025-09-18`、解析失败行、固定 `1.97.1` 等项目只读并显示具体原因；正在构建项目（CodeLeveler，1.90 固定）即使能力已验证也因构建锁阻塞（见 accounting.md）。

## 4. 产物归属证据（Profile bundle 清理）

候选 `rust_profile_artifacts` 仅在以下归属全部成立时 cleanable：

1. profile 根只允许已知 Cargo 生成目录/文件；`deps` 中每个文件必须是 Cargo 命名（16-hex 哈希）且哈希存在于同 profile `.fingerprint` 构建单元集合；`.d/.rlib/.rmeta/.so/...` 同样校验哈希与指纹对应。
2. `.rcgu.o`：
   - stale/legacy 带哈希格式（`<crate>-<16hex>...`）：fingerprint 哈希命中 + 文件身份与快照一致（dev/ino/size）+ 读取前 8 字节为有效 Mach-O/ELF/COFF/wasm 目标文件头；
   - legacy CGU（`<crate>-<16hex>.<crate>.<tag>-cgu.N.rcgu.o`）：fingerprint 哈希 + 内部 crate 名归一匹配 + 目标文件头；
   - active 新格式（`<crate>.<cgu-hash>.<tag>.rcgu.o`）：必须与已验证增量会话中的对象为同一 inode（硬链接证据）；
   - 其他/符号链接/未知文件 → 整个 bundle 阻塞，原因明确。
3. `.fingerprint`/`build` 结构校验：仅接受 Cargo 单元布局；`build` 内符号链接或未知目录（如 SwiftPM 产物链接）阻塞。
4. 保护规则（.env/密钥/用户文件）优先于任何可清理判定；root 最终二进制、`.d`/rlib/rmeta 根输出始终保护，不进入清理候选。
5. 单次树快照同时用于展示统计与删除授权校验；删除执行走 fd 链并比对快照身份，计划后变化跳过/拒绝。

真实目录发现并处理的不规则结构：旧版 CGU 命名、新格式 active CGU、stale 无硬链接 CGU（对象头证据）、未哈希的 `cua_driver_sdk.d`/`libcua_driver_sdk.rlib`、`build` 中的 Swift 产物符号链接 → 后者保持阻塞（unknown/protected），不扩大白名单。

## 5. 清理模式实际行为

| 模式 | 实际对象集合 | 保护 | 说明 |
|---|---|---|---|
| 轻量 `light` | 仅 cleanable `incremental_unit` | 最终二进制/根输出/deps/build/fingerprint 保留 | 重建时部分重编译；最常用低风险 |
| 标准 `standard` | `defaultSelected`：超过 keep_days 的增量单元以及 stale 的可清理 profile bundle（keep_days=0 时全部增量默认选中，bundle 仅 stale） | 同上 | 保留近期增量缓存 |
| 完整 `full` | 全部 cleanable 增量单元 + 已验证 profile bundle（deps/fingerprint/build） | 最终二进制/根输出仍保护；未知/保护规则阻塞 | 重建成本最高 |
| 自定义 `custom` | 严格对应用户逐项勾选 | 同上 | 不自动扩大 |

每种模式在选择器中生成不同选中集合；计划只包含选中项且后端再次校验；无“占位”模式。

## 6. 真实重建验证（隔离测试环境）

隔离真实 Cargo 1.90/1.94/1.95/1.98 + Desktop E2E（lab）：
- Rust 轻量/深度：清理后 `cargo build` 成功、程序运行输出预期值（核心 real_toolchains 回归）；连续两次/多次重建（build/check/test/修改源码后重建/依赖项目重编译/workspace 多 member/共享 target 并发）的完整矩阵未逐项实测，列入 known-limitations.md；
- 固定 1.90 项目：清理后使用真实 1.90 重建成功运行；缺失 pin 只读；
- 跨生态批量：Rust debug/release 与 Node/Python 同批选择，handler 分别确认，Rust 二进制保留并可重建；
- 自定义 target/build-dir、workspace、多 worktree 共享 target：共享/外部目录保护由 `sameDir`/`shared`/`outside_authorized` 判定，外部与共享目录不开放删除；
- 并发：构建锁在计划复核与执行期间检测；计划生成后出现构建锁/目录变化则跳过（E2E 中实际观察到 `DIR_CHANGED` 跳过且未删除）。

## 7. 真实用户目录剩余空间归因（最终数字见 accounting.md）

- R2 的 105+ GiB “尚未开放”并非全是垃圾：由旧/固定工具链大型 Debug deps+incremental、Release/自定义 profile 中间产物、项目根二进制/文档/测试输出、构建脚本/示例/未知命名内容、共享 Worktree target 重叠与 Worktree 与项目合计重复等组成。
- 本轮扩大能力（1.90 legacy 布局、已验证 pinned、legacy/stale CGU 对象头证据、profile 结构校验、active-format 硬链接证据）使大量原本只读的历史 rustc/Cargo 产物可安全开放；剩余只读中最大一块是外部 Agent 正在构建的 CodeLeveler（锁占用期间全部阻塞）以及未归属文件/符号链接所在 bundle（保守保护）。
- 空间统计按物理分配去重：`shared_hardlink_bytes` 在增量单元上显式标注；bundle 的 `allocated_bytes` 包含跨 incremental/deps 的硬链接份额，汇总时 `buildBytes`/totals 已去重，不可把 profile 组件字节与项目 buildBytes 直接相加。详见 accounting.md。