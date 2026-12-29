# 已知限制

1. **最终候选流程缺口**：两处验收修复后重建了最终二进制并重验受影响路径/核心/前端/跨模块，但未在最终二进制重新逐条执行全部 36 个 Desktop 场景（未受影响场景证据来自 `e9b6913` 冻结前驱）。因此严格 F3 判 PARTIAL；不得把本结论宣传为全门禁 CLOSED。
2. **Desktop debug 性能**：最终 debug `.app` 扫描真实目录+3 lab 根后端 61.5s/UI 1m2s，超 60s 目标；release core 同真实目录 26.8s mean。未实施进一步 debug 性能优化；长时驻留（30min）与 WKWebView 独立进程 CPU/RSS 分项未采样。
3. **Tauri 全量测试/clippy**：仅跑 cleanup:: 7 项与跨模块真实 UI 冒烟；全量 2213 lib 测试未运行（隔离/外部依赖风险），既有 `network.rs:558` clippy warning 不在本轮范围。
4. **独立审计**：无外部独立 Agent 可用，采用分离阶段二次审查，独立性有限；W-4 极小 TOCTOU/W-6 归类保守保留。
5. **真实目录数据变动**：外部项目持续构建，只读数值仅代表快照时间点；真实目录 Desktop 扫描含 lab 文件系统总耗时，真实-only 估算约 58s；未对真实目录作任何清理。
6. **发布限制**：未签名/公证、无 Updater 签名私钥（按本地非发布构建 `--no-sign`、`createUpdaterArtifacts:false` 记录，未读取/伪造密钥）；未 push/PR/Tag/Release。
7. **范围**：未进入 R3；未做隔离区/废纸篓实际释放、APFS snapshot/clone 物理释放精确测量（只按 st_blocks 分配估算+卷 delta 参考）；不宣称所有平台/所有工具版本绝对零写入。
