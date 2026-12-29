# Known Limitations（最终）

1. **用户暂缓**：30 分钟长时间稳定性测试/长时内存增长观察按用户明确要求不执行，`LONG_RUNNING_STABILITY = DEFERRED_BY_USER`，不阻塞集成/关闭。
2. **Desktop Debug 性能**：最终 debug `.app` 真实目录独立扫描 64.8–69.0s 后端/68.2–74.8s UI，略超 60s；Core Release 26.80s 达标；Release Desktop 数据见 performance-final.md。
3. **独立审计 4 条 Low**：见 independent-review-final.md（`.git` 超长文件先读后判、prune `None==None` 分支校验 fail-open、loose CGU 单条 blocked 丢弃同组原子语义、formatBytes 1024 二进制却标 KB/MB/GB/TB 及资产行 shared hint）。无 Critical/High/Medium；为保持 36 场景已验收候选冻结，记录为后续维护项。
4. **真实目录并发构建**：CodeLeveler 外部构建活跃时 buildingProjects=1，空间估计保守下降；只读数值是时间点快照，不代表清理能力缺陷；未清理真实目录。
5. **保守安全边界（既有）**：revalidate→git remove 极小 TOCTOU；cherry-pick 失败保守归类；AX 弹窗关闭后焦点恢复不可观测；未知/受保护/锁状态未知绝不自动清理。
6. **发布限制**：本地 `--no-sign` debug/Release 测试构建，缺 Developer ID 签名、公证、Updater 私钥；未 push/PR/Tag/Release，未替换 `/Applications/MuxLayer.app`。
7. **未做的外部验证**：真实付费 Provider 请求、真实用户 Agent 会话、Windows/Linux 真机、APFS snapshot/clone 物理释放精确测量；不在本轮核心门禁或由全量单测本地受控服务替代。
