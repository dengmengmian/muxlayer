# R9 平台状态

| 平台 | 状态 | 说明 |
|---|---|---|
| macOS 编译 | PASS | `cargo test -p muxlayer-cleanup` 213 passed |
| macOS 功能实现 | PARTIAL | R9-005/R9-016/R9-022 及局部计量/分类修复；扫描/索引/规则/卸载/重复缓存未重构 |
| macOS 真实 Desktop | NOT_EXECUTED | 本轮未启动应用，未做真实窗口/视觉/流程验收 |
| macOS 真实磁盘只读 | NOT_EXECUTED | 本轮未重跑真实 HOME/整盘扫描 |
| Windows 编译 | PASS | `x86_64-pc-windows-msvc` `cargo check` 0 error |
| Windows 功能实现 | PARTIAL | 仅核心 crate 可编译；身份/分配大小仍保守占位，执行/隔离仍为 stub |
| Windows 测试 | NOT_EXECUTED | 无 Windows 运行环境，目标测试源码未新增 |
| Windows Desktop | NOT_EXECUTED / BLOCKED | 无环境 |
