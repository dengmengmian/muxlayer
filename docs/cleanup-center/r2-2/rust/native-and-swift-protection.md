# Native / Swift / 未哈希产物保护

## CodeLeveler 实测
- `deps/cua_driver_sdk.d`、`libcua_driver_sdk.rlib`、`libcua_driver_sdk.dylib`、`libcua_driver_sdk.dylib.dSYM`（合计 0.24 GiB）：来自 crate-type 含 cdylib/staticlib 的依赖包（另有 7 个带指纹哈希的 `.d`/`.rmeta` 已按单元归属）。未哈希最终输出来自 Cargo 对 cdylib/staticlib 的 uplift 命名，**文件名不含指纹哈希**，无法映射到具体 `.fingerprint` 单元 → **不删除**，作为 residual 保留并显示。
- `build/apple-cf-84adee34eb9ac2f7/out/swift-build/release -> out/Products/Release`、`build/screencapturekit-d922076663666a9c/...`、`build/apple-metal-1805e187396110db/...`：符号链接为**相对路径且指向本单元 `out/` 内**。R2.2 单元校验接受"目录内相对符号链接"，整个 `build/<pkg>-<hash>` 目录（含 SwiftPM 产物）随其 run-build-script 单元一起清理（合计约 274 MiB）；删除执行不跟随符号链接（fd 相对、`lstat` 复核），且目录内 target 同在单元快照中。
- 越界/绝对符号链接：整目录不归属，并连带保护同包 build-script 兄弟单元（见 `build-unit-cleanup.md` 测试 3）——因为 Cargo 重跑 build script 时不会清理保留的 OUT_DIR，清理一半会导致脚本重跑失败/状态不一致。
- 根目录 `leveler.dSYM`/`leveler-computer-use.dSYM`/`xtask.dSYM` 符号链接指向 deps 内 dSYM：属 profile 根文件，始终保护。
- `examples/` 中符号链接与裸示例二进制：不进入单元模型（当前仅统计），保留。

## 通用性
规则不包含任何 CodeLeveler 文件名/包名特例；判定完全基于 Cargo 指纹命名、目标名、dSYM 结构、对象头与对象内部 CGU/工作区标识。真实工具链矩阵（1.90/1.94/1.95/1.98）与 cdylib 测试均通过。
