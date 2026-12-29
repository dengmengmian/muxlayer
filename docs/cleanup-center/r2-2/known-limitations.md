# 已知限制
- 全量真实目录只读扫描 91.7s（R2.1 56–61s）：单元级校验增加 deps/.fingerprint/dSYM 遍历与 active CGU 内容校验；未做流式/快照共享优化（审计 #3）。峰值 RSS/CPU 未对 Desktop 最终候选采样。
- 新格式 active CGU 仅接受含当前工作区路径的对象；其他 checkout 路径历史 CGU（src-tauri 1.98 GiB）继续保留。
- 未哈希 cdylib/staticlib 输出（cua_driver_sdk.* 0.24 GiB）继续保留；examples 未纳入单元模型（0.94 GiB）；最终二进制始终保护。
- Desktop 最终候选（4c3bc37）未重新打包复跑全部 E2E/视觉；build1 覆盖 E2E-01..10 主流程，E2E-11..17 UI 场景仅核心测试/部分；暗色/英文/多尺寸完整矩阵未覆盖。
- 跨模块回归未跑全量 src-tauri 2213 测试；clippy 新代码存在风格类 warning（无 error）。
- 未 push/PR/Tag/Release；updater 私钥缺失；未进入 R3。
