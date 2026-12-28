# 依赖与许可证审计

## 新增直接依赖

| crate | 版本（解析） | 用途 | 已有？ | 许可 | 为什么不用已有实现 |
|---|---|---|---|---|---|
| serde / serde_json | 1.0.230 / 1.0.157（workspace 继承） | 契约/元数据/解析 | 是（lock 已存在） | MIT OR Apache-2.0 | 仓库标准 |
| walkdir | 根 lock 2.5.1；src-tauri lock 2.5.0（要求放宽为 `"2.5"`） | 不跟随符号链接的目录遍历 | 是（lock 已存在） | Unlicense OR MIT | 标准库无现成递归遍历器，通用基础库 |
| rustix（features=["fs"]） | 1.1.6 | `openat/statat/unlinkat/flock/statvfs` 安全 fd API | 是（lock 已存在） | Apache-2.0 OR Apache-2.0 WITH LLVM-exception OR BSD-3-Clause OR LGPL-2.1-or-later OR MIT OR MPL-2.0 | 核心要求 `forbid(unsafe_code)`，rustix 提供安全封装 |
| tempfile（dev） | 3.27.0 | 测试临时目录 | 是（lock 已存在） | MIT OR Apache-2.0 | 测试隔离 |

- 根 `Cargo.lock` 差异：仅新增 `[[package]] muxlayer-cleanup` 条目（deps: rustix/serde/serde_json/tempfile/walkdir），无传递版本变动。
- `src-tauri/Cargo.lock` 差异：仅 `agentgate` 依赖数组加 `"muxlayer-cleanup"` 与新增同一条目（11 行）；初次以 `walkdir = "2.5.1"` 触发了 40+ 行无关传递升级，已通过把约束放宽为 `"2.5"` 并手工最小化 lock 条目消除；`cargo check --manifest-path src-tauri/Cargo.toml --locked --offline` 与根 `cargo check -p muxlayer-cleanup --locked --offline` 均通过。
- 核心正常+dev 依赖树：`rustix→{bitflags,errno→libc,libc}`、`serde→{serde_core,serde_derive→{proc-macro2,quote,syn,unicode-ident}}`、`serde_json→{itoa,memchr,serde_core,zmij}`、`walkdir→same-file`、`tempfile→{fastrand,getrandom,once_cell,rustix}`。均为通用基础库，无清理业务。

## 许可证与供应链门禁

- `cargo deny check`（src-tauri 图，离线模式因缺平台 crate 下载失败，联网运行）与 main 基线 `81978df` 结果对比：`advisories/bans/licenses/sources` 失败集合**完全一致**，仅 wildcard 计数 `1 → 2`（新增 `muxlayer-cleanup = { path = ... }`；私有 crate `publish=false` 免 license 检查，符合预期）。
- 既有失败项（非本轮引入）：`agentgate` 无 license 字段（基线），wildcard path 规则不适用 public crate；RUSTSEC 漏洞/未维护警告均来自既有 Tauri/zbus 等依赖（RUSTSEC-2026-0371/0372、zbus/zbus_names/zvariant_derive、paste、proc-macro-error、rustls-pemfile、unsafe-libyaml 等）；本轮新增依赖无新增 advisory。
- `cargo test` 通过 `--locked --offline` 验证 lock 与 manifest 一致。
- 无新增 npm 依赖（前端复用现有 zustand/lucide/组件）。
