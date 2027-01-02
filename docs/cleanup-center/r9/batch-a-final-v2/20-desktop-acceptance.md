# Desktop 真实环境验收

- 环境检查（`evidence/desktop-environment.json`）：`CGSSessionScreenIsLocked=Yes`；`screencapture` 未能获得交互桌面；无可用 AX/WebView 树；未绕过锁屏、未改系统权限/TCC、未替换已安装应用。
- 构建：`tauri build --debug --bundles app --no-sign --ci`（测试 identifier `com.mengmian.agentgate.cleanup-r8-acceptance`），生成 `MuxLayer.app` 295.54MiB；二进制 SHA-256 `b23e77a46983d23636a42584494ad010c8d6272ffee5351284f02d2c0f9e9f3b`；前端 dist 82 文件 hash 记录；非生产标识/未签名 debug。
- 运行：隔离 HOME/TMPDIR 启动真实 Tauri 进程存活 3s（RSS 174,256KiB），仅见 Agent Gateway CLI 未安装提示；无可见窗口/渲染/AX/截图证据。
- D01–D40：**0/40 BLOCKED**（未伪造 PASS）；真实 WebView 测试控制自动化未实现。`REAL_DESKTOP_BUILD=PASS`、`REAL_DESKTOP_RUNTIME=PARTIAL`、`REAL_DESKTOP_INTERACTION/D01_D40/FIRST_RENDER=BLOCKED`。
