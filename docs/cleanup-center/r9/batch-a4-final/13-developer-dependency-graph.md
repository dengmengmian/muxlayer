# F3.5 Developer 依赖失效与子进程缓存

## 已实现
1. **Cargo metadata 探针缓存**（`crates/muxlayer-cleanup/src/rustmod.rs`）
   - `probe_input_signature` 基于文件元数据签名（dev/ino/size/mtime/ctime 纳秒）汇总本目录及最多 16 层祖先目录的 `Cargo.toml`、`Cargo.lock`、`rust-toolchain(.toml)`、`.cargo/config(.toml)`，加上固定环境相关项（RUSTUP_TOOLCHAIN/CARGO_HOME/RUSTUP_HOME/RUSTC 等）及解析后的 cargo 程序路径。
   - 命中缓存时复用 `RustBase`（保持 project/manifest 路径为新值），不启动 cargo；失败或取消结果不缓存。
   - 普通源文件（src/main.rs 等）变化不改变签名，因此不会重跑 metadata；manifest/lock/pin/项目或祖先 `.cargo/config` 变化会精确失效。
   - 测试：`cargo_probe_cache_test`：首次 1 次 cargo、未变化 0、源码变化 0、项目 Cargo.toml 变化 1、workspace 根 Cargo.toml 变化 1、`.cargo/config.toml` 变化 1、rust-toolchain 变化重探。
2. **Git node_modules 跟踪缓存**（`crates/muxlayer-cleanup/src/ecosystem.rs`）
   - `node_modules_git_states_for_projects` 的 `git ls-files` 结果按 repo_root + `.git` 索引/配置/HEAD/sparse-checkout/exclude 文件状态签名 + 参数缓存；index 变化（git add/commit）重新执行；工作区源码修改不触发；失败不缓存。
   - `worktree::run_git_c` 保留调用方 `git_ls_files` reason 与 repository_id。
   - 单测：`ecosystem::tests::node_modules_git_tracking_cache_reuses_until_index_changes` PASS。
3. **Cargo version 缓存**（`rustmod.rs`）：按解析后 cargo 程序路径 + 程序文件签名缓存 `cargo --version` 成功结果；避免每个扫描重复 `cargo --version`。
4. 已有项目级增量闭包（`plan_incremental_projects`/`execute_incremental_projects`）保留；缓存使受影响项目重分析时不再无条件重跑 cargo metadata / git ls-files。

## 验证与效果
- `cleanup_r9_a3_incremental_test`：单项目变化仅重分析 1 个项目；修复 watcher 事件尚未到达的测试竞态（有界轮询显式刷新），1 passed。
- 真实 Release 首扫子进程：dev 94（v2 110）、HOME 114（v2 206）、内部盘 115（v2 137）。
- 真实内部盘自然复扫：52 子进程（cargo_metadata 6 + git_worktree 34 + 其他 12），dev 受影响项目从全量 47 cargo 降到 6。

## 未完成
- Workspace/Repository/Worktree/Asset 完整依赖图对象模型与逐对象失效原因 trace 字段（input_revision_before/after、changed_dependencies、reused/recomputed、git/cargo_invocations 等）尚未持久化输出；目前只有模块级 `module_reuse_reasons` + 全局 ProcessRecord。
- Git worktree 发现/状态（`git_worktree` 34 次自然复扫）尚未缓存，仍为主要残余子进程来源。
- 普通源文件变化仍会使受影响项目重跑 `scan_with_source` 的 sizing/资产分析（虽然 cargo metadata 已缓存命中）；尚未做到只更新文件统计而不重建项目资产。
- 全局/智能/浏览器缓存生态探针（go/npm/pnpm/yarn/python/uv）在每次 smart 扫描仍可能各执行一次 --version/cache 查询，未做进程级版本缓存（已有部分全局缓存环境探测）。
