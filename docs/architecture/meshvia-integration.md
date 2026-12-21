# MuxLayer 工程合并架构边界（MeshVia 渐进式迁移）

状态：M0 基线，2026-12-21。来源与许可见根目录 `MESHVIA-PROVENANCE.md`。

## 1. 一个产品、一个仓库、一套发行

- 唯一开发主仓库：AgentGate（产品名 MuxLayer，Bundle ID `com.mengmian.agentgate` 保持不变）。
- MeshVia 原仓库保留为迁移来源与恢复点，不再作为独立桌面产品加新功能。
- CodeLeveler 保持独立仓库，通过现有 Agent Gateway / Runtime 接口接入，源码不合入。
- 按功能成熟度逐模块迁移；每个能力最终只有一个权威实现。未集成能力不暴露、不自动启动、不申请权限。

## 2. 分区与构建边界

| 路径 | 归属 | 构建方式 |
|---|---|---|
| `src/` | MuxLayer React 前端 | pnpm / Vite |
| `src-tauri/` | MuxLayer 桌面外壳与 AI 服务（Model Gateway 等） | 独立 Cargo 包，保持原 `src-tauri/Cargo.lock` 与桌面/CLI 构建路径；M0 暂不并入根 workspace |
| `crates/`、`services/`、`native/` | MeshVia 迁移组件（Network Gateway、Mesh/Device Runtime、Controller/Relay/Edge、平台 Host） | 根目录统一 Cargo workspace（`Cargo.toml`）；UNLICENSED |
| `apps/client/` | MeshVia 原 Tauri 前端与外壳，仅迁移参照/回归入口，非最终入口 | 独立包（workspace exclude）；计划在对应能力被 MuxLayer UI 取代后退役 |
| `fuzz/` | 独立 fuzz workspace | 独立构建 |

不把 Controller、Relay、Edge 链接进桌面进程；不同时把两个 Tauri 外壳作为产品入口。

## 3. 四个运行时边界

| 边界 | 职责 | 当前权威实现 |
|---|---|---|
| Model Gateway | Provider、模型协议转换、模型选择、AI 请求路由、故障转移、Token/成本 | `src-tauri/src/gateway` 等现有 MuxLayer 代码 |
| Network Gateway | 网络代理、规则分流、实际出口、连接追踪、流量接管、MITM、JS 脚本、Surge 模块、未来 TUN/旁路网关 | 迁移后的 `crates/meshvia-gateway` |
| Device Runtime | 设备身份、Mesh 组网、配对/共享、会话、SSH/SFTP、远程桌面、家庭出口、设备间通信 | `crates/meshvia-connect`、`meshvia-core`、`meshvia-session`、`meshvia-desktop`、`services/*` |
| System Runtime | 系统级网络观测、进程观测、资源监控、进程-连接关联、平台网络控制、权限与生命周期 | 现有 `meshvia-desktop::{processes,inspect,gateway/system_proxy}` 与 `native/*`；M0 不另建空壳 crate |

Model Gateway 与 Network Gateway 属于不同协议层，禁止合并为同一个路由引擎。未来 Model Gateway 可经 Network Gateway 指定真实出口，但不得默认开启 MITM。

## 4. 平台权限边界

- GUI 不以 root / 管理员运行；特权网络操作（路由、DNS、TUN、系统代理、系统过滤）只经平台 Helper / Service。
- 网络接管、系统代理、TUN、家庭出口、旁路网关必须统一所有权与代次协调，防止重复接管、路由/代理环路、DNS 泄漏、覆盖第三方 VPN、退出后断网、崩溃残留代理、多运行时同时管理同一份网络状态。
- 已有实现：macOS UTUN helper + 路由/DNS 事务 + journal 恢复；Windows Host 服务（真机未验收）；Linux 开发 Host。均未自动启动。

## 5. 数据与身份兼容

- MuxLayer 保留现有安装与更新身份、数据目录、SQLite 数据、Provider/API Key、线路、请求历史、Agent/会话与用户设置。
- MeshVia 迁移必须保留 Device ID、设备私钥、Controller 信任、已加入网络、配对与授权、SSH Key/Host Key 信任与 Alias、节点订阅、规则、模块、调试 CA、系统代理/网络接管恢复 journal。
- 禁止通过重新生成设备身份规避迁移；禁止合并后同时运行两个拥有相同设备身份、代理端口或接管权的实例。详细方案见 `docs/dev/meshvia-integration-m0/data-migration.md`。

## 6. 配网与进程观测原则

- 系统网络观测（所有可观测连接、进程）独立于代理接管状态；不把代理连接列表冒充系统全量连接，不把路由推断冒充实际出口证据。
- 进程、连接、AI 请求、规则与出口建立基于真实证据的统一关联模型，避免多层重复统计；无法确定的字段明确显示未知及原因。
- 进程管理需防 PID 重用误杀、操作前重校验身份、保护关键系统进程与自身服务、命令行敏感参数默认脱敏、区分信号发送成功与进程实际退出。
- 完整产品契约见 `docs/architecture/network-center-contract.md`。

## 7. 前端退役计划

`apps/client/` 仅作迁移参照与回归入口：
1. 各能力的 MuxLayer 权威 UI 完成真实验收后，逐页替换并禁用对应旧入口；
2. M0–M2 期间不新增 MeshVia 独立产品功能，不将旧外壳打包进 MuxLayer 发行物；
3. 全部迁移模块完成后移除旧前端与 `apps/client/src-tauri`（候选里程碑 M3 结束）。

## 8. 许可与可见性

MeshVia 来源组件保持 UNLICENSED，不随根 MIT 许可证重新授权；公开范围决定前禁止 push / 公开 PR / Release / 上传私有源码、历史与证据。