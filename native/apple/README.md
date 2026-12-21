# Apple Host（macOS / iOS P0）

状态：**Native Build PASS（unsigned，本机与 CI）/ Real Device BLOCKED（无签名身份、无 provisioning profile、无 Apple Developer team）**。

GitHub Actions `macos-15` 已重复验证 macOS host+appex 与 iOS Simulator app+appex 的 unsigned `BUILD SUCCEEDED`；这不代表 Network Extension 或包收发可用。当前阻断与判别证据见 [`docs/roadmap/p0-closure-report.md`](../../docs/roadmap/p0-closure-report.md)。

## 已实现

- Swift `PacketTunnelProvider`：`NEPacketTunnelProvider`、IPv4/IPv6 `NEPacketTunnelNetworkSettings`、路由/DNS/MTU、真实 `NEPacketTunnelFlow` 读写、`NWPathMonitor` 网络变化、sleep/wake、provider 消息（snapshot/selftest）。
- Rust `meshvia-ffi`：有界 push/pull 数据包桥、事件 JSON、自测、panic 隔离；通过静态库链接进 appex。
- macOS 宿主 App + `ControlServer`：POSIX Unix socket（0700 目录 / 0600 socket）、同 UID 校验、64 KiB 帧上限、类型化命令；Tauri 客户端只通过此通道操作 VPN。
- iOS 独立验证 App + appex：系统 VPN 授权、启动/停止、状态与自测；真实设备验收仍需签名。
- Entitlements/Info.plist/App Group/Xcode 项目生成脚本。

## 构建（本机已执行）

```bash
scripts/build-apple-core.sh
cd native/apple
xcodebuild -project MeshViaApple.xcodeproj -target MeshViaMacHost \
  -configuration Debug SYMROOT="$PWD/build/macos-sym" OBJROOT="$PWD/build/macos-obj" \
  CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO build

xcodebuild -project MeshViaApple.xcodeproj -target MeshViaIOS \
  -sdk iphonesimulator -configuration Debug \
  SYMROOT="$PWD/build/ios-sim-sym" OBJROOT="$PWD/build/ios-sim-obj" \
  ARCHS=arm64 ONLY_ACTIVE_ARCH=YES CODE_SIGNING_ALLOWED=NO CODE_SIGNING_REQUIRED=NO build
```

生成项目（修改源文件列表后）：

```bash
ruby scripts/generate-apple-projects.rb   # 需要 xcodeproj gem
```

## macOS 控制通道实测（本机已执行，unsigned）

```bash
codesign --force --sign - native/apple/build/macos-sym/Debug/MeshViaMacHost.app/Contents/PlugIns/MeshViaMacTunnel.appex
codesign --force --sign - native/apple/build/macos-sym/Debug/MeshViaMacHost.app
open native/apple/build/macos-sym/Debug/MeshViaMacHost.app
cargo run -p meshvia-control --example probe
```

实际结果：

- Probe 成功返回 `mac_os`、`signed_build=false`、`vpn_management_available=true`、`vpn_configured=false`。
- Start 返回类型化错误 `8005 NEVPNErrorDomain 5: permission denied`。
- 失败后未留下 MeshVia 配置；只读检查确认系统原有 Outline VPN 配置未被读取/修改（宿主只匹配 `com.meshvia.app.host.tunnel`，绝不回退到其他 provider）。
- 原因：无 Apple Developer 签名身份、无 Network Extension entitlement/provisioning profile。不得将该结果解释为 VPN 可用。

## 真实设备验收所需前提

1. Apple Developer Program 团队与有效签名证书。
2. `com.apple.developer.networking.networkextension`（packet-tunnel-provider）entitlement 与 provisioning profile。
3. 唯一 App Group（当前 `group.com.meshvia.app` 需在开发者账号注册）。
4. macOS 宿主 bundle id `com.meshvia.app.host` + appex `com.meshvia.app.host.tunnel`；iOS App `com.meshvia.app.ios` + appex `com.meshvia.app.ios.tunnel` 的匹配签名。
5. 真机安装后执行：系统授权 -> 建立隧道 -> IPv4/IPv6 自测 -> 停止 -> 路由/DNS 恢复 -> 睡眠/唤醒/网络切换。

## 限制

- 未在真实 Mac/iPhone 上签名、安装、运行；无真实包收发证据。
- iOS 模拟器构建不能证明 VPN entitlement 或 NEPacketTunnelProvider 可用。
- Tauri 与 macOS 宿主当前通过本地控制 socket 集成；正式发布可将 appex 嵌入 Tauri App 并用同一边界直连，但 P0 未做签名/嵌入验证。
- P0 无身份、P2P、Relay 或远程服务。
