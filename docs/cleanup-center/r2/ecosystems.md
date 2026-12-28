# 多语言生态支持矩阵

| 生态 | 扫描/归属/空间 | 实际清理 | 恢复验证 | 状态 | 说明 |
|---|---|---|---|---|---|
| Node.js 项目依赖 | 支持（package.json/lockfile/workspace/pnpm link/PnP 识别） | 支持清理 node_modules（需用户选择，不自动） | 隔离 lab：清理后离线 `npm install` 成功并运行 | PASS | 保护 package/lock/源码/外链目标/私有或不可确认归属；不执行项目脚本 |
| Node 项目缓存 | 支持 `.next/cache`、`.turbo`、`.vite`、`.parcel-cache`、`node_modules/.cache` 等已知缓存 | 支持 tree 清理 | 重新构建验证 | PASS | 不因 dist/build/out/release 名称删整目录 |
| npm 全局缓存 | 统计 `_cacache` | 只读 | — | 只读 | 不自动全量 force clean |
| pnpm Store | 受控探测路径、悬空引用估算 | `pnpm store prune`（官方） | 隔离 Store 测试通过；真实 lab 未破坏项目依赖 | PASS（命令） | 仅 prune，不删 Store 根/项目依赖；其他版本 sibling store 只读 |
| Yarn | 版本检测、项目内缓存识别为受控/只读 | 只读 | — | 只读（环境未装 Yarn） | 不删除版本控制内 Zero-Install/PnP 文件 |
| Go Build Cache | GOCACHE/自定义环境扫描 | `go clean -cache` | 隔离 GOPATH/GOCACHE/GOMODCACHE：清理 67MB→8KB，重新 `go test`/运行通过 | PASS | 官方命令固定 cwd/env |
| Go Module Cache | 统计 | 只读 | — | 只读 | 不执行 `go clean -modcache`；离线/私有模块风险 |
| Python venv | pyvenv.cfg 校验、依赖恢复依据 | 支持清理经确认的 `.venv`/`venv` | 隔离 lab 清理后重建并运行程序 | PASS | 系统 Python/Conda/无恢复依据/含可编辑本地项目/受保护内容/运行中阻止 |
| Python `__pycache__` | `.py` 对应源文件校验 | 支持清理 | 重新运行生成 | PASS | 仅字节码无源码（可能为唯一可用程序）阻止 |
| pytest/mypy/ruff 缓存 | 识别项目内已知缓存 | 支持 | 工具重建 | PASS | 不触碰源码 |
| pip Cache | 受控探测 | `pip cache purge`（官方） | 测试覆盖（隔离缓存） | PASS（命令） | 固定 cwd、`PYTHONSAFEPATH=1`、PIP_CACHE_DIR 限定 |
| uv Cache | 探测/只读 | 只读 | — | 只读（环境未装 uv） | 官方缓存命令人工维护 |
| Electron | 识别 Electron 项目；`~/Library/Caches/electron`、`electron-builder` 下载缓存 | tree 清理（allowlist） | 单元测试（含 symlink 拒绝）；本机无真实 Electron 构建产物实验 | 实现/测试，真实项目未验证 | 签名证书、安装包、正式 app、node_modules/dist 不纳入；leaf 为 symlink 时一律拒绝 |
| Swift Package | Package.swift + `.build` 识别 | 只读/blocked 若含 checkouts | — | 只读 | 环境/安全边界未开放清理 |
| Xcode DerivedData | 路径/占用只读统计 | 只读 | — | 只读 | 无法可靠确认使用/关联状态；不自动清 Archives/证书/模拟器 |

全局缓存页面按开发生态展示路径、工具状态、大小、可清理估算、共享/恢复/网络影响与保留原因；工具未安装时显示未安装/未发现，不伪造 0 B 或可用性。受保护/排除规则同样作用于官方命令资产的缓存路径。
