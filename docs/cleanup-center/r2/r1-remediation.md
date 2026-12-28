# R1 遗留收口

| 项 | 结果 | 证据/边界 |
|---|---|---|
| Cargo/Git 子进程取消 | PASS | `proc.rs` 自有进程组 + 超时 + 输出上限 + 取消标志；只终止本次创建的子进程/进程组；超时后管道收集有上限，孙进程持有管道不再无限阻塞（新增回归测试） |
| 执行异常与逐项历史 | PASS | 每项 `Started/Outcome` 落盘；`Interrupted`/`RecoveryRequired`；重启不自动重放；崩溃后从已落盘明细重算汇总（新增 Store 回归测试） |
| 原生目录选择器 | PASS | 正式 WKWebView 中打开 NSOpenPanel、进入并选择真实测试目录、确认添加、重新扫描；移除扫描根不删除磁盘目录 |
| 键盘与可访问性 | PARTIAL | Checkbox/按钮原生 AX press、语义标签、焦点/关闭逻辑、唯一 label、弹窗与危险确认均有代码与自动化验证；逐键 Tab 全链路人工走查未完整留证 |
| Incremental 白名单复核 | PASS | 仅允许结构可验证的 `.o`/`.bin`/metadata、rcgu、库文件、fingerprint `output-*` 等；同名用户文件/未知结构/符号链接保留；新增回归测试 |
| 文件系统竞态边界 | PASS（有残余边界） | fd-relative `openat/unlinkat(O_NOFOLLOW)`、精确快照复核、live nlink；最终 rename 与外层目录替换的极小窗口仍记录为残余边界，不宣称绝对原子 |
| 构建与签名 | BLOCKED（发布范围） | `pnpm tauri build --debug --bundles app` 已生成可用 `.app` 后因缺少 updater 私钥退出 1；未伪造/替换密钥；应用本体本地验收通过，正式发版签名/公证不在本轮授权 |
