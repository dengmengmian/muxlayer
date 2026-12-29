# 混合目录安全验证

R2.2 要求：未知/受保护对象完整保留，且不应连带阻止完全独立的安全单元。

## 真实隔离测试覆盖（`crates/muxlayer-cleanup/tests/r22_unit_cleanup_test.rs`）
| 场景 | 预期 | 实测 |
|---|---|---|
| 正常 Cargo 地建 + 未知可执行/`.o`/`.rmeta`/伪造 `<crate>-<16hex>.rlib`/`.env` | 未知全保留、字节不变；deps 仅剩未知；`.fingerprint`/`build` 清空；重建/测试/运行/二次构建成功 | PASS |
| 外部目录符号链接（deps 内 link→root 外文件）、用户子目录、`.env` | 保留 symlink 本身且不跟随、外部文件不变、用户子目录不变 | PASS |
| 扫描后新增文件 | 计划阶段 `DIR_CHANGED` 拒绝；执行前新增 → 跳过、零删除 | PASS |
| build.rs 目录内相对符号链接 | 允许，随单元清理，重建成功 | PASS |
| build.rs 越出单元目录的符号链接 | 该目录不归属并保留；同包 build-script 兄弟单元耦合保留；其余单元清理；重建成功 | PASS |
| active CGU 假内容/改名/未知 crate | 拒绝并保留 | PASS |
| 联合清理（incremental + 单元）共享硬链接 | 全部完成，无残留 session，重建成功 | PASS |
| 自定义 profile + 拆分 build-dir | 单元清理，双 profile 重建成功 | PASS |
| 1.90/1.94/1.95/1.98 真实工具链 | 每版本清理→重建→测试→运行成功 | PASS |

## 未纳入清理的残余（`examples/`）
- `examples/` 仍仅统计（0.94 GiB on CodeLeveler）；未纳入本轮单元模型，故随工作树预清理/整组验证路径处理。

## 边界
- 一个未知/特殊对象只阻止其所属单元（如未知文件落在某单元校验范围）或耦合 build-script 对；其他独立单元照常清理。
- 根目录快照要求精确一致：任何并发写入 → 跳过并提示重新扫描（不动态扩大范围、不删除新文件）。
