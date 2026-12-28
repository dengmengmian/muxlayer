# 已知限制与未验证范围

1. **只在 macOS 27.3.1 / arm64 / APFS / Cargo 1.95.0 实测**；Windows、Linux（含 GNU 锁语义）未验证；其他 Cargo 版本只读不清理。
2. **签名/打包分发**：debug `.app` 与 `.app.tar.gz` 已生成并可运行，但 updater 签名需要私钥（未提供），本机 release 签名/公证/发布未验证；不将本地通过等同发布资格。
3. **原生目录选择器**：锁屏自动化会话中只能验证 NSOpenPanel 打开/取消，实际选择文件走产品内“手动输入路径”正式入口；未在交互式桌面手动点选。
4. **扫描取消外部命令窗口**：文件系统遍历/sizing 取消实测 4–6ms；但运行中的 `cargo metadata`（≤10s）与单次 `git status/merge-base/cherry`（≤5s）不会立即被 kill，取消后可能最多等待个位数秒（审计低危 #12 未修）。不造成删除风险（取消发生在扫描阶段/执行按项检查）；记录为后续改进。
5. **panic 恢复**：`execute_plan` 内部 panic 被 `catch_unwind` 捕获并写失败结果/历史，但无逐项增量回写，可能把已删除项显示为 Failed/0 字节；文案已明确“可能已部分删除且不会恢复，请重新扫描核对”。正常错误/取消路径有完整逐项结果与历史（`cancel-result.png`）。非正常进程崩溃重启会恢复 Running 为 Interrupted/RecoveryRequired 且不自动续跑。
6. **取消/部分失败权限场景**：核心测试覆盖；Desktop 未构造执行期 chmod 失败的真实弹窗（E2E-09 说明）。
7. **TOCTOU 残余**：fd 相对删除 + 每文件/最终目录身份复核消除了路径前缀/符号链接/替换类攻击，但最终 `unlinkat(parent_fd, leaf, REMOVEDIR)` 前存在同 uid 并发替换同名空目录的极小窗口（R0 威胁模型已接受）；不宣称原子回滚。
8. **硬链接/克隆/压缩等物理占用**：reclaimable 为 nlink<=1 的分配块估算；APFS clone/sparse/跨项目共享无法精确归因；卷可用空间变化仅供参考，不承诺等于释放量。
9. **项目发现**：不递归依赖目录；仅对 Cargo 读取 `cargo metadata --no-deps --offline`（净化 env，不继承当前 shell CARGO_TARGET_DIR 等，以项目配置为准）；非 Cargo 语言仅统计不清理；无法解析的项目只读并标注。
10. **性能**：10k/100k/1M 文件数据来自本机 APFS harness，未在 Desktop 跑 1M；两阶段遍历（发现+sizing）保留；未做基于测量的复杂优化。
11. **跨功能**：未跑完整 MeshVia workspace 重型集成/Playwright/真实代理网络测试（本轮未改其业务；未触碰真实系统网络）；cargo-deny 存在与基线相同的既有 advisories/wildcard 失败（见依赖审计），无新增。
12. **审计残余低危**：#7 panic 历史不完整、#12 取消不可中断外部只读命令；其余 10 项已修。
