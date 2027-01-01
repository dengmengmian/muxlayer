# Real Tauri Desktop Acceptance — Batch A Final Closure

## 1. 构建结果（真实执行）

- 命令：
  ```bash
  MUXLAYER_DATA_DIR_ID=com.mengmian.agentgate.cleanup-r8-acceptance \
  RUSTC_WRAPPER= CARGO_INCREMENTAL=0 \
  ./node_modules/.bin/tauri build --debug --bundles app --no-sign --ci \
    --config '{"identifier":"com.mengmian.agentgate.cleanup-r8-acceptance","bundle":{"createUpdaterArtifacts":false},"build":{"beforeBuildCommand":""}}'
  ```
- 结果：成功构建 `src-tauri/target/debug/bundle/macos/MuxLayer.app`（293.63 MiB）。
- `Info.plist` 的 `CFBundleIdentifier` = `com.mengmian.agentgate.cleanup-r8-acceptance`
  （隔离测试 ID，不等于生产 `com.mengmian.agentgate`）。
- 二进制：`Contents/MacOS/MuxLayer`，SHA-256
  `01d3dca279aebecb58b7486d23e63afe99cfac00b379f08da3698aa006e78f81`，
  candidate commit `7d396ba698a4ceb9af17fbb7bc66a89dac716fde`。
- 前端产物：`tsc --noEmit`、`vitest run`（82 files / 1144 tests）、`vite build`
  均已在同一候选通过。

## 2. 真实启动结果

- 通过 `scripts/cleanup-acceptance/s_r8_desktop.py --mode lab` 启动真实 Tauri
  App（非 mock、真实 WebView/WKWebView + Rust 后端），隔离 lab
  `/private/tmp/muxlayer-r9-a-final-desktop-lab`，隔离数据目录
  `com.mengmian.agentgate.cleanup-r8-acceptance`。
- 进程真实启动：PID 30452；`evidence/app.log` 有启动日志（仅 Agent Gateway CLI
  未安装提示，与清理中心无关）；隔离 HOME/AppData/SQLite 路径均未命中生产目录。
- **环境阻塞**：`r3ui trusted` 返回 `trusted=true`，但窗口列表只显示
  `Window Server Display 1/3 Shield` 与 `loginwindow` 保护窗口，无法获得
  MuxLayer 的可交互窗口/WebView AX 树；真实 Desktop 自动化脚本在等待
  “清理导航/开始扫描/推荐清理”时全部超时，没有取得截图或真实渲染状态。
  这是当前运行环境的显示会话锁定/屏蔽，不是通过修改系统权限或绕过安全机制解决。

## 3. D01–D40 实际状态

| 测试 | 状态 | 说明 |
|---|---|---|
| D01–D40 | BLOCKED / NOT_EXECUTED | 真实构建成功并已启动进程，但屏蔽窗口无法获得可见 WebView/AX 树；无法真实点击、渲染、截图或做交互验收。未伪造 PASS。 |

辅助结果：
- 前端自动化（store/IPC/调度、渲染逻辑、tsc/vitest/vite build）已 PASS，但不等价于
  真实 Desktop GUI 交互。
- 既有 R8 Desktop 脚本确认可以构建与启动；其 `app ready` 等检查在当前环境全部
  FAIL，原因是窗口不可见/无 AX 树，不能归为产品通过。
- 独立隔离 App 未替换 `/Applications/MuxLayer.app`，未触碰生产配置/数据库。

## 4. 验收结论

- `REAL_DESKTOP_BUILD = PASS`
- `REAL_DESKTOP_RUNTIME = PARTIAL`（真实进程启动成功；无可见窗口/渲染证据）
- `REAL_DESKTOP_INTERACTION = BLOCKED`（显示会话 shield）
- `DESKTOP_R8_ARCHITECTURE` / `DESKTOP_THREE_STEP_WORKFLOW`：仅代码与前端自动化
  覆盖，真实 GUI 验收未完成，不能标 PASS。
