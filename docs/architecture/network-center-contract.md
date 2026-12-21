# MuxLayer 网络中心产品契约

状态：2026-12-21 确定，仅契约与审计基线；不表示相关能力已实现或已验收。实现路线见 `docs/dev/meshvia-integration-m0/migration-roadmap.md`。

## 1. 定位

MuxLayer 网络中心不是单纯的代理客户端，而是：

**Clash Verge 类代理管理 + Surge 类网络分析与控制 + 系统活动监视器 + AI 请求链路追踪。**

即使完全不使用 AI，用户也可独立使用网络中心。

## 2. 系统级持续网络观测

尽可能持续看到本机所有可观测客户端、应用和进程的网络活动；不要求先开启代理。

应覆盖：本机应用与进程；TCP / UDP / IPv4 / IPv6；本地地址与端口；远端地址与端口；域名及归属证据；DNS 请求与解析结果；实际网络接口与实际网络出口；上传/下载速率；累计流量；活动连接与已结束连接；失败原因；Mesh 网络流量；MuxLayer 自身流量；AI Agent 与普通应用流量。

必须区分四类事实：
1. 系统观测到的连接；
2. Network Gateway 实际接管的连接；
3. 经明确授权进行协议分析或 MITM 的请求；
4. 当前不可观测或无法确定归属的流量。

禁止把代理连接列表冒充系统全量网络连接；禁止把路由推断冒充实际出口证据；无法确定应用、域名、出口时明确显示未知及原因。

## 3. 完整网络走向

统一关联模型尽可能还原：

```text
应用 -> 进程 -> 网络连接 -> AI 请求（如存在） -> 命中规则 -> 网络接管路径 -> 实际出口 -> 目标服务器
```

AI 请求 ID、连接 ID、进程身份、规则 ID、出口 ID 需有明确关联机制，基于真实证据，避免同一流量多层重复统计。

## 4. 网络连接管理

基于平台能力与实际接管状态提供：搜索/筛选/排序；应用维度连接；连接详情与实际走向；断开连接；阻止目标域名或 IP；阻止指定应用联网；指定应用/进程出口；创建永久规则；临时阻止/放行；对授权目标开启 HTTPS 调试。

未接管或无法控制的连接必须明确显示操作限制；禁止用结束整个应用冒充断开单条连接。

## 5. 全量进程监控

进程列表独立于代理状态，不只展示有网络连接的进程。支持：权限范围内可观测进程；应用聚合与独立进程视图；PID / PPID；启动时间；父子进程树；CPU / 内存；上传/下载速率与累计流量；活动连接数；可执行文件路径；进程状态；用户归属；系统进程标识；搜索/筛选/排序/详情。网络连接页与进程页双向关联。

## 6. 进程管理

按权限提供：正常结束、强制结束、查看进程树、打开可执行文件目录、查看进程网络连接、设置应用联网规则、指定网络出口。

安全要求：防 PID 重用误操作；操作前重校验进程身份与启动时间；保护关键系统进程及自身关键服务；敏感命令行参数默认隐藏或脱敏；高风险操作明确确认；区分信号发送成功与进程实际退出。

## 7. 平台观测能力目标

| 平台 | 评估方向 |
|---|---|
| macOS | Network Extension（NetworkExtension 框架）、系统网络/进程观测与签名 entitlement |
| Windows | WFP / ETW、Wintun、服务权限边界 |
| Linux | eBPF / netlink、nftables/路由控制 |

需验证：无代理连接观测、进程-socket 关联、每进程流量、TCP/UDP/QUIC 可见性、短生命周期连接、DNS 关联、实际出口识别、应用级网络控制、单连接断开、权限/签名/entitlement、开销。平台能力不假定可用；能力矩阵（无特权 / 需用户授权 / 需特权 Helper / 需系统扩展与签名 / 当前不可实现 / 未验证）见 `docs/dev/meshvia-integration-m0/platform-capability-matrix.md`。

## 8. 安全与真实性底线

- 高级能力（MITM、JS、Surge、TUN、旁路网关）安全与正确性未达标前不得因源码迁入而自动启用。
- 默认关闭 MITM；授权域名精确匹配、不可由模块自行扩大；上游 TLS 验证不可关闭；出口失败不静默直连。
- 未完成验收的能力不得在 UI 宣称可用。
## 9. M1 实现状态（2026-12-21）

本节记录契约落地后的实际边界；详细台账、证据与未完成项见本地 `docs/dev/network-center-m1/`（`report.md`、`acceptance-matrix.json`）。

| 领域 | 权威实现 | M1 状态 |
|---|---|---|
| 原生配置/导入/订阅/编译 | `crates/muxlayer-network`（MIT） | 已实现：版本化配置、事务保存/回滚/备份、Keychain 凭据分离、Clash/URI 兼容性分类、订阅 diff/稳定 ID、原生导入导出 |
| 规则引擎/策略组/出站/连接追踪 | `crates/meshvia-gateway`（UNLICENSED，唯一转发引擎） | 已实现规则种类/规则集/四类策略组/应用入口/限速/新协议 HTTPS Proxy/Trojan；MATCH/规则优先级按契约；PROCESS-NAME 规则由应用 identity 替代 |
| 应用级无 TUN 控制 | 每策略专用 loopback HTTP/SOCKS 入口 + 启动环境变量 | 已实现并真实验收；NETransparentProxyProvider 因缺少 macOS Network Extension profile 为 BLOCKED，不做透明劫持 |
| DNS | `muxlayer-network::dns` 并注入网关解析 | UDP/TCP/DoT/DoH、缓存、最长后缀分流、IPv4/6、fail-closed；outbound/via 与 fake-ip 明确不支持 |
| 系统代理 | `meshvia-desktop::SystemProxyManager` 事务 | 实现并用 FakeSetup 验证接管/恢复/崩溃恢复；未修改用户当前被占用的真实系统代理 |
| 系统观测/进程管理 | `observer.rs`/`processes.rs`（无 root） | netstat+lsof 回退+nettop；只读观测与身份校验进程管理；连接级字节在 lsof 回退时不可用并明示 |
| 流量调控 | `inbound.rs` RateController、连接/配额 | 阻断、断开、上下行限速、并发、配额、固定出口已实现；优先级调度与临时放行计时未实现 |
| AI 请求关联 | AiHooks + 本地回环 shim + AI 入口 | Provider 主机规则与多对多连接关联已实现；Agent 级路由仅存校验不生效；不使用真实外部 Provider 凭据验收 |
| HTTP/MITM/JS/模块 | `meshvia-gateway` | HTTP/1.1 加固与撤销终止会话已实现；JS 沙箱支持受限请求/响应改写与 Mock，`$httpClient`/`$persistentStore` 未实现；模块事务启停/持久化/恢复已实现，Surge 全量与外部脚本审批未实现 |
| TUN / LAN / MeshVia 数据迁移 / 真实业务全链路 / 1h+8h 长稳 | — | 未实现或未执行，状态 FAIL / NOT RUN；因此 M1 整体 NOT CLOSED，不得宣称完整日常替代全部既有代理产品 |
