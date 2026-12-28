# 自主研发边界

- 全部业务逻辑为 MuxLayer 自主设计与实现；未复制、翻译、fork、依赖、调用或分发任何第三方清理项目（Tencent Lemon Cleaner、Pearcleaner、Mole、Agentdisk、cargo-sweep、Worktrunk、Kondo）的源码、规则库、识别数据库或二进制。
- 调用的官方工具仅为系统/生态官方能力：`cargo metadata`/`cargo --version`（只读探测）、`git worktree list/remove/prune`、`go clean -cache`、`pnpm store prune`、`python3 -m pip cache purge`（管道具体缓存目录且启用 `PYTHONSAFEPATH`），均在固定 cwd、清理环境、超时、输出上限、取消和路径白名单下执行，且受 MuxLayer 计划/保护/复核约束。
- 删除实现：自研 fd-relative 目录删除与快照校验；官方工具用于官方维护动作，不替代保护策略。
- 验收覆盖：见 [rust.md](rust.md)、[worktree.md](worktree.md)、[ecosystems.md](ecosystems.md) 与核心 crate 测试（`cargo test -p muxlayer-cleanup`）。
