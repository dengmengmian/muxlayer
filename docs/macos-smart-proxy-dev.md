# 在本机测试 MuxLayer 智能代理

| 命令 | 用途 |
| --- | --- |
| `pnpm tauri dev` | 前端热更新，裸进程不包含系统扩展 |
| `pnpm dev:macos` | 编译调试版应用和真实 Swift 扩展，检查包结构，不使用 Developer ID 签名，不能激活扩展 |
| `pnpm dev:macos --notarize` | 用本机 Developer ID 签名并向 Apple 提交调试包公证，生成供实机测试的应用 |

两种打包命令均不会安装或启动应用。默认产物位于 `target/macos-dev/debug/bundle/macos/MuxLayer.app`。签名版本单独输出到命令末尾打印的 `target/macos-dev/notarized.*/MuxLayer.app`，请使用本次成功公证的产物。

## 实机测试前

需要 macOS 15 或更高版本、Xcode 命令行工具、原生架构 Rust 工具链和已安装的项目依赖。签名时，钥匙串中必须有两份描述文件共同授权的 Developer ID Application 证书和私钥，以及可用的 notarytool 钥匙串凭据。设置以下环境变量后再运行带 `--notarize` 的命令。

| 环境变量 | 内容 |
| --- | --- |
| `MUXLAYER_HOST_PROFILE` | 主应用的 Developer ID 描述文件路径，包含系统扩展安装权限 |
| `MUXLAYER_EXTENSION_PROFILE` | 透明代理系统扩展的 Developer ID 描述文件路径 |
| `MUXLAYER_NOTARY_KEYCHAIN_PROFILE` | 已保存的 notarytool 钥匙串配置名称 |

调试包使用原应用标识并共享本机配置。先退出正在运行的实例并保留现有应用副本。将已公证的包放在「应用程序」目录后启动，详见 [Apple 系统扩展安装说明](https://developer.apple.com/documentation/systemextensions/installing-system-extensions-and-drivers)。测试首次启动可使用新的 macOS 测试账户，系统扩展安装状态由整台 Mac 共享。

## 验收

1. 自动连接已启用且选择智能代理时，未安装的扩展应显示「安装系统扩展」。已有明确关闭配置时，进入「网络 → 概览」手动选择智能代理。
2. 点击「暂时跳过」，确认本地代理仍可用，重新启动不重复弹窗。点击「开启自动代理」应能再次进入引导。
3. 选择安装或更新。若需要批准，点击「前往授权」，在系统设置中允许 MuxLayer 网络扩展。保留引导，返回应用时应自动继续。若 macOS 要求重启，按系统提示操作。
4. 检查 `systemextensionsctl list` 中对应扩展的启用状态。确认概览仅在扩展和网关确实连接后显示「智能代理已开启」。用测试应用访问一个已知地址，在「网络 → 活动」核对实际接管记录。
5. 关闭自动代理后检查本地监听仍在，重启后不会再次自动接管。

## 无签名回归

```sh
bash scripts/test-macos-dev.sh
pnpm exec vitest run src/components/layout/AppShell.test.tsx src/pages/network/NetworkCenter.test.tsx
cargo test --manifest-path src-tauri/Cargo.toml --lib app::commands::network::
```

构建测试使用隔离的签名和公证替身。交互测试使用模拟的 Tauri 返回值，不会写入 macOS 网络配置。
