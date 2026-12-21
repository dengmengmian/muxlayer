# macOS UTUN 开发 Host（Development Backend）

状态：**真实 UTUN 门禁 PASS**（真实接口、IPv4/IPv6 内核回包、路由、停止清理、崩溃恢复、失败回滚、控制协议）；**正式 macOS Network Extension 仍 BLOCKED**（签名）。
正式 macOS 产品 Host 仍是 `native/apple` 的 `NEPacketTunnelProvider`；本目录不替换它，也不会在网络扩展启动失败时自动接管。完整结果见 [`docs/roadmap/p0-macos-utun-report.md`](../../docs/roadmap/p0-macos-utun-report.md)。

## 为什么存在

正式 Network Extension 需要 Apple Developer 团队、签名证书和 packet-tunnel-provider entitlement。为了让 Rust Mesh Core 在真实 macOS 网络栈上开发 P1/P2，本目录提供一个**仅开发使用**的 raw UTUN Host：

- 创建真实 `utunN` 内核控制接口。
- 配置专用测试地址与路由（默认 `10.213.77.1/24`、`fd7d:213:77::1/64`，测试路由 `10.213.99.0/24`、`fd7d:213:99::/64`）。
- 通过现有 `NetworkHost`/`TunDevice` 契约接入同一个 `meshvia-core`。
- 通过现有 `meshvia-control` JSON 协议向 Tauri 暴露 Probe/Start/Stop/SelfTest。

## 结构

- `native/macos/meshvia-macos-utun`：`UtunHost`、真实 utun 控制 socket、4 字节地址族头、异步读写、地址/路由配置、状态文件、回滚与冲突检查。
- `native/macos/meshvia-dev-host`：`meshvia-dev-host` 二进制。
  - `--backend utun`：唯一允许的后端；没有隐式 fallback。
  - 默认模式：同用户 Unix socket 控制服务。
  - `--once`：真实启动 → IPv4/IPv6 自测 → 停止 → 清理验证 → 二次启动/停止。
  - `--capture PATH`：在自测期间用 `tcpdump` 抓取真实 utun 流量。
  - `--crash-after-start`：Gate C 异常退出测试（进程 abort，内核关闭 fd）。
  - `--fail-after-address`：地址配置后注入失败，验证回滚。

## 安全边界（重要）

- 只有独立的 `meshvia-dev-host` 需要 root；Tauri WebView 和普通客户端不以 root 运行。
- dev host 不接受任意命令：只接受现有类型化控制协议中的 Probe/Status/Capabilities/Snapshot/Start/Stop/SelfTest。
- Start 的 `TunConfig` 必须落在固定开发范围：
  - 地址：`10.213.77.0/24`、`fd7d:213:77::/64`；必须各一个。
  - 路由：`10.213.77.0/24`、`10.213.99.0/24`、`fd7d:213:77::/64`、`fd7d:213:99::/64`。
  - 禁止默认路由、DNS、非 split-tunnel。
- Host 层再次校验范围；控制层校验不是唯一防线。
- 只使用 macOS 官方工具边界：`/sbin/ifconfig`、`/sbin/route`，参数由解析后的 `IpAddr`/前缀和内核返回的 `utunN` 生成，**不经过 shell**。
- 不关闭 SIP、不加载 kext、不使用私有 API、不修改全局 DNS、不修改默认路由、不关闭防火墙。
- 不打开或复用已有 `utunN` 单元：`sc_unit=0` 让内核分配新单元，接口名从 `UTUN_OPT_IFNAME` 读取并校验为 `utunN`。
- 启动前检查测试地址是否已被其他接口占用；如果已有路由**同等或更具体**地占用测试前缀，则失败，不覆盖其他 VPN。
- 如果已有路由**更宽泛**（例如全隧道代理的 supernet 或默认路由），MeshVia 允许添加更具体的专用测试路由；其他 VPN 的路由本身不被修改，停止时只删除 MeshVia 自己添加的路由。测试期间仅测试前缀临时走 MeshVia，其余流量仍走原 VPN。
- 状态文件记录 pid/接口/地址/路由；异常退出后，若接口已消失则下次启动清除记录；若接口仍存在则失败关闭，不触碰未知接口。
- 控制 socket：`~/Library/Application Support/MeshVia/control.sock`，0700 目录、0600 socket，`getpeereid` 只允许调用用户；已有活动宿主时拒绝替换。
- 抓包仅写入用户指定路径；不包含 payload 内容分析。

## 兼容性风险

`com.apple.net.utun_control` / `PF_SYSTEM` 是 macOS 长期存在、被多种开源 VPN 使用的机制，但它**不是 Apple 承诺兼容性的公开 Network Extension API**。本后端因此：

- 只用于开发与本地网络实验；
- 不进入 Tauri 正式安装包；
- 不作为正式 macOS 产品的启动路径；
- 正式发布仍必须使用签名 Network Extension。

## 构建与测试

```bash
cargo build -p meshvia-dev-host
cargo test -p meshvia-macos-utun -p meshvia-dev-host
cargo clippy -p meshvia-macos-utun -p meshvia-dev-host --all-targets -- -D warnings
```

无需 root 的验证：

```bash
# 预期 PermissionDenied（3001），不会创建接口
./target/debug/meshvia-dev-host --backend utun --once

# 控制通道 Probe（用户身份）
./target/debug/meshvia-dev-host --backend utun --socket /tmp/meshvia-dev.sock &
MESHVIA_CONTROL_SOCKET=/tmp/meshvia-dev.sock ./target/debug/examples/probe
```

## 真实 UTUN 门禁（需要用户 sudo 授权）

```bash
# Gate A/B/C：真实接口、IPv4/IPv6 自测、路由、抓包、停止/恢复、二次启动
sudo ./target/debug/meshvia-dev-host --backend utun --once --capture /tmp/meshvia-utun.pcap

# Gate C 异常退出：abort 后接口应消失，下一次开始清除 stale state
sudo ./scripts/macos-utun-crash-check.sh
```

这两条命令会创建并删除 MeshVia 自己的 utun 与测试路由；不会修改默认路由、DNS、防火墙或其他 VPN。

## Tauri 集成

把 `meshvia-dev-host` 以用户授权方式启动后，现有 Tauri 客户端会通过同一 socket 读取到：

- `platform=mac_os`
- `signed_build=false`
- `packet_tunnel=true`
- `detail="development backend: utunN (...)"`
- 真实 runtime snapshot、metrics、自测结果

UI 会明确显示 “未验证签名” 和 development backend；不会显示 Mesh Peer 在线。

## 不包含

P1 身份/加密、P2P NAT 穿透、Relay、多跳、Remote 与 Publish。UTUN Host 只是把真实 macOS 数据面接到现有 Core，供后续 P1/P2 本地实验使用。
