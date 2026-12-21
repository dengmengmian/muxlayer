# MeshVia 迁移源码来源与许可声明

本仓库自 M0（2026-12-21）起承载从私有仓库 MeshVia 迁入的源码组件。

- 来源仓库：`/Users/mengmian/Develop/app/dengmengmian/MeshVia`
- 来源提交：`40cef29462f37be625ae2f4aa30935ed8d1c23ea`（tree `25675eda457765e0822f06a27c1ed72d1ff8cd71`，`main`，工作区干净）
- 迁移内容：`crates/`、`services/`、`native/`、`apps/client/`、`protocol/`、`tests/`、`fuzz/`、部分 `scripts/`、根 `Cargo.toml` / `Cargo.lock` / `deny.toml`
- 逐文件映射与排除项见本地开发文档 `docs/dev/meshvia-integration-m0/source-migration-map.md`（该目录不入库）

## 许可

- 上述 MeshVia 来源组件沿用原项目的 `UNLICENSED` / `publish = false`（见根 `Cargo.toml` 的 `[workspace.package] license = "UNLICENSED"` 与 `apps/client` 的 `private: true`）。
- 根目录 `LICENSE`（MIT）仅覆盖 MuxLayer 原有代码及明确标注为 MIT 的原创部分，**不覆盖** MeshVia 来源组件。
- 在项目所有者明确决定公开范围与授权方式之前：不得将 MeshVia 来源组件重新授权为 MIT，不得 push 到公开远端，不得创建公开 PR / Release / CI artifact。

## 迁移来源细节

- 仅迁移源码与测试，不迁移 `target/`、`node_modules/`、`dist/`、`gen/`、`native/apple/build/` 等构建产物。
- 未迁移 `docs/roadmap/` 证据、`deploy/controller/mafan/` 真实部署配置等含真实主机/个人标识/抓包/二进制证据的内容；它们保留在原 MeshVia 仓库。
- `apps/client` 为 MeshVia 原前端与 Tauri 外壳，仅作为迁移参照与回归入口保留，不是最终产品入口，退役计划见 `docs/architecture/meshvia-integration.md`。