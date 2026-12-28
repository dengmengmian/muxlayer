# 项目发现、Workspace 与自定义构建目录

- 标记文件：`Cargo.toml`、`package.json`、`go.mod`、`pyproject.toml`/`requirements.txt`/`setup.py`/`setup.cfg`、`Package.swift`；`.git` 目录标识 Git 仓库。仅 Rust 开放清理，其余只读统计。
- 发现剪枝：不进入 `node_modules/target/.build/.venv/venv/.Trash/.gradle/__pycache__/.next/.nuxt/.turbo`，避免把依赖/构建产物中的子工程识别为用户项目；符号链接不跟随；嵌套项目父级 sizing 时排除子项目目录避免重复统计。
- Cargo Workspace：通过 `cargo metadata --no-deps --offline`（净化 env、10s 超时、输出上限）按 `workspace_root` 合并成员到根项目；成员目录不再作为独立 Rust 项目，且不把成员 base 计入共享 target 判定。
- 自定义目录：读取 metadata 的 `target_directory` 与 `build_directory`，识别 `.cargo/config.toml`/`CARGO_TARGET_DIR`（注意：清理/扫描时 env 是否继承？——`cargo metadata` 使用净化 env 去除 CARGO_TARGET_DIR/CARGO_BUILD_*，因此以项目配置文件相对/绝对路径为准；不自动继承用户当前 shell 临时 env 作为历史构建路径，不做外推）。`custom` lab 项目配置 target-dir=custom-target、build-dir=custom-build，真实扫描/清理验证通过。
- 共享目录：多个 kept 项目 base 解析到同一 target/build 时标记 shared → 项目/rows `Protected`，不生成候选（`shared1`/`shared2` 共用 `shared-target`/`shared-build`，UI 显示 Shared/Protected）。
- 授权范围外构建目录：`outside_authorized=true`，不扫描、不清理、不自动扩权，UI 仅显示状态与原因。
- 不执行不受信任项目代码：只运行 `cargo metadata --no-deps --offline`（不构建，不运行 build.rs/脚本/hooks）；发现/元数据/Worktree 读取只读。
- 测试：`tests/scan_rust_test.rs` 5 项（workspace/custom/shared/nested、排除/保护/权限/symlink、rows/候选分类、组件分类与硬链接、取消）。
- 未验证：非默认 Cargo 配置层级的所有组合、CARGO_BUILD_BUILD_DIR 等环境变量在历史构建中的影响；无法确认的项目只读并明确标注。
