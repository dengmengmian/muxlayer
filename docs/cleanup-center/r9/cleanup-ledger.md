# R9 临时资源清理台账

| 资源 | 归属 | 处理 |
|---|---|---|
| `/private/tmp/muxlayer-r9-dev/`（probe1-5、baseline-test.log、win-check.log、test-*.log） | 本轮创建 | 已删除 |
| 各类 `TempDir` 测试夹具 | 本轮自动化测试运行时创建 | 测试结束由 tempfile Drop 清理；未触碰真实用户目录 |
| 真实用户文件/缓存 | 用户所有 | 未删除、未移动、未修改 |
| 审计临时目录 `/private/tmp/muxlayer-r9-fixtures` 等 | R9 Master Audit 阶段 | 本轮未创建、未删除 |

未执行真实应用卸载、真实隔离区清理、真实项目缓存清理。
