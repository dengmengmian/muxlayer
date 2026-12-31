# 00 执行总结（R9 Master Audit）

- 审计基线：`main` `f5f870c`（R8 已合入，工作区原为干净；本轮仅新增审计文档与 `scripts/cleanup-engine-audit/`，未改生产代码、未提交、未 push）。
- 环境：macOS 26.6.2 / Apple M3 / 16 GiB / APFS 460 GiB（可用 ~89 GiB）/ rustc 1.98.0 / release 构建。
- 证据：`/private/tmp/muxlayer-r9-results/`（原始 JSON/日志，本地保留，不提交）；可复验脚本见 `scripts/cleanup-engine-audit/`。
- 本轮未删除/卸载/修改任何真实用户文件；破坏性实验仅在 `/private/tmp/muxlayer-r9-fixtures/` 隔离夹具执行。

## 核心结论

1. **当前慢的根因**：没有平台原生批量枚举、同一文件多遍遍历（开发扫描 discovery+sizing+资产树快照+Python walk；全盘协调器 disk→large→dupes→dev→smart 串行）、大量外部子进程（真实 HOME dev 扫描 1,175 个，其中 635 个 `cargo metadata`）、全量树快照/内存树（整盘峰值 356 MB），且无持久索引/事件流。
2. **实测性能**：真实 HOME 开发扫描 **60.7 s**（discovery 9.33 / metadata 12.50 / sizing 12.52 / worktrees 1.66 / analysis 18.52 / global 2.33）；`/` 整盘磁盘扫描 **101.2 s**（3.5M 文件、4.35M metadata lookup、峰值 356 MB，含 `/System` 42.8 GiB 等非清理目标）；HOME 磁盘扫描 87.1 s；原生 `getattrlistbulk` 并行 PoC 同 HOME **31.8 s**（2.7× 更快、内存 48.5 MB），仓库目录 135 ms vs MuxLayer accounting 804 ms（6×）。
3. **空间统计**：macOS 分配空间口径（`blocks*512`+硬链接去重）与 `du` 误差 0.18%；但 APFS clone 未识别（隔离实验报告 freed 64 MiB 实际释放 0）、项目/模块间硬链接去重不一致、`reclaimable` 在 `cleanable=false` 时仍非零、`build` 指标按目录名命中导致虚高。
4. **历史 361.81 vs 97.23 GiB**：不是同一口径不能相减；R2.1 文档已有 264.58 GiB 真实分解（CodeLeveler Cargo 1.90 debug deps 233.78 GiB 等被证据阻塞、src-tauri stale CGU 约 33.5 GiB、受保护根输出、重复统计 23.37 GiB 等）；当前环境数据已变化（HOME 项目总 121.57 GiB / build 92.95 GiB / cleanable 73.19 GiB），本轮完成同口径精确对账。
5. **误删/漏删**：安全执行链（fd 相对、O_NOFOLLOW、身份/树快照复核、隔离区 NOREPLACE、恢复不覆盖、保护只增不减）在夹具中表现可靠；发现真实缺口：Cargo 1.98 split build-dir 项目完全无候选（`.cargo-build-lock` 未识别，测试已证实）、dupes 对硬链接文件内容副本漏报、Git 跟踪的 `node_modules` 仍可手动清理、Swift `.build` 不可清理、Java/Android/容器/AI/国内软件/Windows 栈整类无规则。
6. **Windows**：当前不是“未来扩展”而是**不可用**——`muxlayer-cleanup` Windows 目标 15 个编译错误，身份/分配空间用错误占位值，执行/隔离/恢复全是 stub，应用/启动项/保护/规则全为 macOS 假设；无真机/VM，`WINDOWS_NATIVE_RUNTIME = BLOCKED`。已交付 Windows 原生 PoC（`FileIdBothDirectoryInfo`+USN，交叉编译通过）和 `windows/acceptance.ps1` 真机验收包。
7. **架构建议**：保持 Rust 核心 + Tauri；新增平台原生枚举层、统一 Inventory、SQLite 持久索引（先 benchmark）、FSEvents/USN 增量（带丢失回退）、统一空间口径与置信度、声明式+原生混合规则引擎、应用归属模型、Windows 全链路；保留并强化现有安全执行/计划/隔离链；不引入微服务/守护/驱动/插件运行时。

## 关键门禁结果

- 审计完成：**PARTIAL**（30 门禁中 24 PASS、3 PARTIAL：索引/增量基准与独立复审、Windows benchmark BLOCKED；其余见 30）
- 当前产品质量：**FAIL**（Windows 不可用、1.98 build-dir、clone 释放高估、dupes 硬链接漏报、覆盖/性能缺口）
- 架构就绪度：**PARTIAL**；实施就绪度：**PARTIAL**
- macOS 运行验证：**PASS**（只读 + 隔离实验）；Windows 运行验证：**BLOCKED**
- 审计门禁通过 ≠ 产品无缺陷。

## 文档导航

00 总结 · 01 架构 · 02 能力清单 · 03 外部项目 · 04 许可证 · 05 扫描器审计 · 06 macOS 原生 PoC · 07 Windows 原生 · 08 性能基准 · 09 持久索引设计 · 10 增量设计 · 11 规则覆盖 · 12 开发资产 · 13 真实磁盘未分类 · 14 空间对账 · 15 APFS/NTFS · 16 安全审计 · 17 卸载审计 · 18 归属模型 · 19 重复引擎 · 20 目标架构 · 21 能力矩阵 · 22 规则引擎 · 23 数据模型/迁移 · 24 性能目标 · 25 问题清单 · 26 路线 · 27 验收契约 · 28 Windows 验证 · 29 独立复审 · 30 最终门禁。

**单文件合并版（供外部评审/发给 ChatGPT）**：`R9-MASTER-AUDIT-CONSOLIDATED.md`。
