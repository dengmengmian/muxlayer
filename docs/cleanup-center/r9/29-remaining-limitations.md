# 剩余限制与已知问题

## 产品缺陷（本轮未修复）

- APFS clone 仍未识别：删除/恢复/purge 的 freed 仍可能高估（R9-010/R9-024）。
- Unix 扫描仍为多遍、单线程 walkdir + 每文件 lstat，无原生批量枚举、无共享 Inventory、无持久索引、无 FSEvents；57 秒级性能目标未改善（R9-004/006/007/008/012/023）。
- 规则覆盖仍窄：Java/Android/容器/AI/国内软件/Windows 开发栈/浏览器/Go 项目级规则缺失（R9-015/R9-021）。
- 应用卸载/归属/共享组件保护仍为旧实现（R9-018/R9-019）。
- 重复引擎无内容缓存、无并行哈希、无 clone 检测（R9-017）。
- Desktop 仍由前端串行编排 + 全量 JSON/轮询（R9-007/R9-026）。
- `protected_bytes` 仅局部修正；完整 Accounting 模型与跨模块去重未实现（R9-013/R9-025）。
- R9-009 扫描范围与文案一致性问题仍在。

## Windows

- 仅编译通过；`fsmeta` 非 Unix 身份 `dev/ino=0`、`nlink=1`、`blocks=0`（未知/保守，不冒充分配大小）。
- 执行/隔离/恢复仍为 `unsupported_platform` stub；保护策略、应用发现、启动项、USN、reparse 防护未实现。
- 无 Windows 真机/VM/runner，运行时状态 BLOCKED。

## 测试环境

- 本机缺少 Cargo 1.94/1.95，多工具链测试显式 skip。
- 隔离 HOME 下 pnpm corepack 需联网，相关官方命令测试显式 skip。
- 全量测试高负载并发下曾出现 2 次偶发失败，未定位根因，需在 CI 用固定资源复验。

## 未执行验证

- 真实 Tauri Desktop 启动与 35 项流程、视觉回归、真实 HOME/整盘只读对账、真实隔离清理/恢复、性能基准、独立复审、本地 main 集成。
