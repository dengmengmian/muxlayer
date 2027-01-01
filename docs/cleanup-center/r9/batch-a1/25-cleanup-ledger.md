# 25 临时资源清理台账（Batch A.1）

## 已清理（归属可验证，均为本任务创建）

- `/private/tmp/muxlayer-r9-a1-bench/`：合成基准输出/日志、真实索引基准输出、dev-scan 输出、vitest 全量日志。
  - 基准数据库（`scale-*`、`home-index.sqlite*`、`disk-index.sqlite*`）由测试/基准工具自动删除或未保留；目录已整体删除。
- 未创建任何临时 git worktree、临时分支或监听服务。
- 无残留 `muxlayer-index-bench` / `muxlayer-index-real` / `bench-muxlayer` / `vitest` 进程（清理后进程检查为空）。
- `muxlayer-cleanup` / `muxlayer-index` 测试夹具均在 `tempfile::TempDir` 内自动销毁。

## 明确保留

- 当前分支 `cleanup-engine-r9`（未合入 main）。
- 本地提交与全部代码/文档/证据（`docs/cleanup-center/r9/batch-a1/evidence/` 为脱敏数据，不含真实用户路径、原始全盘索引或数据库）。
- 用户既有文件、真实索引、缓存、隔离区均未触碰。

## Git 状态

- Repository: `dengmengmian/AgentGate`（remote `muxlayer`）
- Branch: `cleanup-engine-r9`
- Initial HEAD / Tree: `d3bcf74724a908de9417da511b1a8c757d960637` / `403b0252de5fbd725050ae3b1d55b5877fc57c11`
- Code candidate commit: `f1709f55645a2d5186792cb32924146183ad8de6`（tree `8edb316f32b9f777200f6272e34ab21d9ce24688`）
- Commits:
  - `6999705` perf(index): staged chunked generations, compact schema and fast recovery
  - `2c60f6d` fix(cleanup): coordinator lifecycle, exclusions, coverage and partial streaming
  - `f1709f5` docs(cleanup): record batch A.1 implementation, benchmarks and acceptance
  - 本台账与复审记录随后续 docs addendum 提交（不改变代码候选 tree）。
- Main Before / After: `4fba70c29c27c1b476a95e11fd196b1e4e165f02` / 未变
- Working Tree: 干净（docs addendum 提交后）
- Temporary Worktrees: 无
- Remaining Temporary Resources: 无
- Push / Tag / Release: 均未执行
