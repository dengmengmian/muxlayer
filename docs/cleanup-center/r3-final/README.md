# Cleanup Center R3–Final

本目录记录 Cleanup Center R3–Final 的产品实现、架构、安全模型、真实 macOS 验收、性能、已知限制与最终门禁。

- 分支：`feature/cleanup-r3-final`（本地）
- 起始 main：`a3517601a0d1bcad065ee52e1681488e012f510a`
- R2.3 历史基线：`c3f85d8041d117239d104efe7627901195656be4`
- 产品提交：`3737609`（Core）、`7bf1141`（Tauri 适配/IPC）、`4d3033f`（Frontend）
- 文档/生成类型提交见 git 历史；main 集成结果见本目录 `final-gates.json` 与最终报告

## 交付能力
- R3 软件卸载、关联文件、应用残留（证据模型 L1/L2/L3、共享容器、系统/运行保护、官方卸载器识别）
- R4 智能清理（13 条规则、浏览器缓存白名单、日志/临时/安装包/残留、可取消扫描、废纸篓清空显式确认）
- R5-A 磁盘分析（概览/树/Treemap/分类/硬链接/包/取消/局部刷新）
- R5-B 大文件管理（多目录/阈值/筛选/保护/批量/隔离恢复/排除共享）
- R5-C 重复文件（尺寸→指纹→SHA-256→逐字节校验、保留副本保护、硬链接组、O_NOFOLLOW）
- R5-D 性能与短周期稳定性测量
- R6 启动项只读诊断与能力矩阵（绝不调用 sfltool/特权工具）
- 统一隔离区/恢复/历史（两阶段 journal、恢复冲突、purge ack、reconcile、分页）

## 文档索引
- `architecture.md` / `safety.md` / `acceptance.md` / `performance.md`
- `known-limitations.md` / `user-guide.md`
- `final-gates.json`（机器可读状态）
- 开发过程账本（未纳入仓库的 `docs/dev/cleanup-r3-final/`）：baseline-audit、decisions、defect-ledger、implementation-ledger、capability-matrix、acceptance-matrix、progress

## 约束遵守
- 未 push、未创建远程 PR/Tag/Release、未替换 `/Applications/MuxLayer.app`、未使用 sudo/特权 helper、未修改系统安全设置/TCC/SIP、未执行 `sfltool resetbtm`、未对真实用户数据执行破坏性清理。
- 真实用户环境仅只读扫描，使用独立编译期应用数据目录 ID，并在验收后删除该隔离测试数据目录。
- 30 分钟长稳测试按用户决定延期（`LONG_RUNNING_STABILITY = DEFERRED_BY_USER`，不阻塞本轮关闭）。
