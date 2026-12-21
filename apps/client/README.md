# MeshVia Tauri 2 Client（P0）

状态：P0 客户端已接入真实本地控制通道；四端实机 VPN 验收仍 BLOCKED。

## 已实现

- 五个一级页面：Devices / Networks / Remote / Publish / Settings。
- Networks：平台能力、原生宿主 Probe、VPN 状态、启动/停止、IPv4/IPv6 回环自测、运行时指标、类型化错误、MTU 与本地测试隧道参数。
- 所有数据经 Tauri Rust 后端 -> `meshvia-control` 本地通道 -> 原生宿主（macOS Network Extension 宿主 / Windows Service）读取；WebView 不持有系统 VPN 权限。
- 无假设备、假在线、假 P2P、假成功：宿主不可用或未签名时直接显示类型化错误。
- Remote/Publish 明确显示 P4/P5 未实现状态。

## 运行

```bash
cd apps/client
npm ci
npm run build

# 桌面开发（需先启动 macOS 原生宿主，见 native/apple/README.md）
npm run tauri dev
```

生产打包未启用（`src-tauri/tauri.conf.json` 中 `bundle.active=false`）；签名、公证、安装包与自动更新属于后续工作。

## 架构规则

- UI 文案只做 i18n 展示；状态/权限/错误码来自 Rust 类型，不解析自然语言。
- 启动/停止命令只表示宿主接受了请求；真实状态以 Probe/Snapshot 为准。
- 本地测试隧道（随机 Network ID）未加入任何 Mesh 网络；不产生 Peer 或转发。
- 设备身份为 P1 工作；P0 显示“未初始化”，不伪造。
