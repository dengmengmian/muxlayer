# Git 与临时资源台账

## 分支与提交
- 开始：`main` @ `7440a69`（clean），从 main `b15caf5` 的旧分支 `cleanup-r9-a4` 已不存在。
- 创建本地 `cleanup-r9-a4`（从 `7440a69`），保持 `main` 不变（`7440a69`）。
- 本轮提交：
  - `613b5c4` fix(cleanup): isolate cargo fixtures, stop codesign on scan path, add structured process trace
  - `3583e39` feat(cleanup): object-level large updates, probe caches, unified module plan routing
  - 后续 docs 提交仅新增 `docs/cleanup-center/r9/batch-a4-final/`。
- 未 merge 到 main，未 push，未 tag，未 release，未替换已安装 MuxLayer。

## 数据安全
- 真实 HOME/开发目录/内部盘仅只读枚举/派生；所有破坏性测试在 tempfile/`/private/tmp` 隔离夹具中执行；未触碰真实用户文件。
- 未修改系统权限/TCC、未提权、未安装工具链、未修改 `~/.cargo/config.toml`。

## 临时资源
- 基准原始日志：`/private/tmp/muxlayer-a4-*.log`（脱敏摘录已写入 evidence，结束后删除日志）。
- Release 测试构建产物位于 `src-tauri/target/`（构建缓存，不在版本控制）。
- 无本轮创建后遗留的夹具数据库/隔离区/用户数据副本。
