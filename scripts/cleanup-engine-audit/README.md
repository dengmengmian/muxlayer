# MuxLayer Cleanup Engine R9 Audit — 可复验脚本与 PoC

本目录只包含审计与基准工具，不属于生产执行路径，不修改 `src-tauri/` 或
`crates/muxlayer-cleanup/` 正式代码。

| 目录/文件 | 用途 |
|---|---|
| `make_fixtures.py` | 在 `/private/tmp/muxlayer-r9-fixtures` 生成可重复的扫描基准夹具（只写临时目录） |
| `make_false_positive_fixtures.py` | 生成规则误判/保护夹具（`target` 个人文档、`build` 用户数据、git 跟踪的 dist/node_modules、敏感文件等） |
| `macos-native-scanner/` | 独立 Rust PoC：std::fs 与 `getattrlistbulk(2)`，串行/有界并行四种实现，只读 |
| `windows-native-scanner/` | Windows Rust PoC：`GetFileInformationByHandleEx(FileIdBothDirectoryInfo)` + 可选 USN；macOS 上仅交叉编译检查，真机运行见 `windows/` |
| `bench-muxlayer/` | 只读基准/审计 harness，直接调用 `muxlayer-cleanup` 的扫描/统计/隔离 API；不调用执行/删除计划 |
| `run_real_benchmarks.sh` | 真实 HOME 只读基准驱动（原生扫描、磁盘扫描、智能扫描、应用/残留、重复/大文件） |
| `windows/acceptance.ps1` | Windows 真机只读验收脚本（夹具 + 扫描 + 可选 USN/卷扫描） |

## 构建

```bash
cd scripts/cleanup-engine-audit/bench-muxlayer && cargo build --release --offline
cd ../macos-native-scanner && cargo build --release --offline
cd ../windows-native-scanner && cargo check --target x86_64-pc-windows-msvc --offline
# Windows 真机：cargo build --release
```

## 复验示例

```bash
python3 scripts/cleanup-engine-audit/make_fixtures.py
scripts/cleanup-engine-audit/macos-native-scanner/target/release/macos-native-scanner-poc \
  --impl bulk-parallel --root /private/tmp/muxlayer-r9-fixtures/bench/many_small --threads 4
scripts/cleanup-engine-audit/bench-muxlayer/target/release/bench-muxlayer accounting \
  --path /private/tmp/muxlayer-r9-fixtures/bench/many_small
```

所有真实 HOME / 整盘运行均为只读；原始结果写到 `/private/tmp/muxlayer-r9-results/`，
不进入仓库。隔离清理/恢复实验只在 `/private/tmp/muxlayer-r9-fixtures/` 内进行。
