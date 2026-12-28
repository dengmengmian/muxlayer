# Rust 深度清理

## Cargo 能力矩阵

| Cargo 版本 | target 发现 | build-dir | 锁协议 | Incremental | Profile 清理 | 完整构建清理 | 实测状态 |
|---|---|---|---|---|---|---|---|
| 1.95.x（本机 1.95.0） | 支持 | `build.build-dir`/`build_directory` | Cargo 1.95 metadata + 构建锁快照 | 已验证 | 已验证 | 已验证（真实清理+重建） | 真实环境通过 |
| 1.94.x / 1.98.x | 能力组合验证 | 能力组合验证 | 能力组合校验 | 已验证（fixture/规则测试） | 已验证（fixture） | 具备能力条件时开放 | 测试验证；本机无对应版本二进制，未做真实工具链实验 |
| 1.90.x | 仅 metadata 只读 | metadata 缺少 build_directory 时只读 | — | 只读 | 只读 | 只读 | 真实用户目录遇到（含 CodeLeveler）并保持只读 |
| 其他/未知版本 | 只读分析 | 只读 | — | 不开放 | 不开放 | 不开放 | 保守拒绝清理 |

- 判定按能力组合（版本 + metadata 字段 + 构建锁/目录结构），不是简单放宽版本白名单；旧计划在运行时重新探测 cargo 版本并失效。
- 含 `rust-toolchain`/`rust-toolchain.toml` 的项目固定使用当前工具链只读分析，不切换/安装工具链，不开放清理。

## 构建目录与产物分类

- 识别：普通项目、Workspace、虚拟 Workspace、Member、嵌套、Worktree 内项目、共享 target、自定义 `CARGO_TARGET_DIR`/`build.target-dir`/`build.build-dir`/`CARGO_BUILD_BUILD_DIR`、外部/跨目录、Profile、目标三元组。
- Profile 目录结构：`deps`、`.fingerprint`、`build` 整体作为 bundle 复核；根目录最终二进制、`.d` 文档/示例、未知文件、符号链接、共享构建目录、候选用文件一律保留。
- Cargo 1.95 真实结构支持：dot 风格 `crate.<hash>.<cgu>.rcgu.o`、`lib*.{rlib,dylib,so,a,d}`、`<crate>.d`、`.dSYM`、fingerprint `output-*`；仍需结构/命名校验，非法或未知条目阻塞该 bundle。
- 四类模式：
  - 轻量清理：已验证 Incremental session（R1 能力）及默认安全可再生产物；保护最终二进制/未知/共享/构建中/候选。
  - 标准清理：仅默认选中经独立验证可再生的旧 Profile bundle 行（需满足保留天数/状态）；不按后缀删 deps/fingerprint 内部文件。
  - 完整构建清理：用户主动选择整个已验证 Profile（如 debug/release/自定义/指定 triple）bundle；明确提示下次需重新编译；共享 target、构建锁被占用/未知、配置变化、未知条目会阻止或缩小范围。
  - 自定义清理：按 Profile/triple/构建目录/已识别类别/保留时间/具体单元选择；零选择不生成计划；模式切换清空旧选择；仅清理所选。
- 每次生成计划与执行前都复核 Cargo 配置/构建锁/目录身份/内容快照/工具链；构建中或元数据失败不清理。
- 共享 target 由多项目引用时只读保护；候选二进制（根目录、自定义输出）、验收脚本/报告、用户文件不纳入 bundle。

## 真实重建验证（隔离 lab）

- 对 lab 中真实 Cargo 项目执行轻量清理与深度 Profile 清理（完整模式一次计划 9 项，含 incremental + profile bundle；解决 hardlink 导致复核误判后通过），清理后 `cargo build`、`cargo test`、运行程序成功；用户源文件、Cargo.toml/Cargo.lock、候选二进制完整；预计与实际空间变化记录在历史/日志。
- 本机真实开发目录中占大头的项目使用 Cargo 1.90 或含工具链固定配置，保持只读；清理收益仅来自 1.95 能力覆盖项目。

## Cargo 全局缓存边界

- Registry cache/source、git db/checkouts 仅统计展示只读；不直接清空 `~/.cargo`，不动 bin/config/credentials/toolchains；私有依赖默认不认为可再生。隔离真实测试未清理用户真实 Cargo 全局缓存；本轮只读分析基于用户目录。
- Go/pip/pnpm/Electron 的全局缓存安全范围见 [ecosystems.md](ecosystems.md)。
