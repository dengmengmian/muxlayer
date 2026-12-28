# 依赖与许可证

- `crates/muxlayer-cleanup` 保持 `publish = false`、`license = "UNLICENSED"`，私有授权意图未改变；仓库整体许可证与 MeshVia 迁入代码授权未修改。
- 直接依赖变化：核心 crate 新增 `rustix` 的 `process` feature（同一 1.1.6 版本，用于安全的进程组 `setpgid`/`kill_process_group`，仍不含 `unsafe` 代码）；其余核心依赖沿用既有 `serde`、`serde_json`、`walkdir`、`rustix(fs)`。
- 无新增清理类第三方库、无新增 npm 运行时依赖、无随包分发第三方清理二进制。
- `Cargo.lock` 未新增包版本（feature 不改变锁定的包图）；Tailwind/React 等前端依赖未变。
- 许可证边界：不自编法律条款；私有授权与第三方基础依赖原许可证保持不变。`publish = false` 不影响本地构建、测试与私有分发；本轮未执行发布流程。
